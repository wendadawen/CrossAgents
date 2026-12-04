# CrossAgents Architecture

CrossAgents is a multi-vendor coding agent orchestrator built as a 10-crate Rust workspace paired with a multi-platform TypeScript/React monorepo (`packages/{protocol,core,link-wasm}` + `apps/{desktop,mobile,web,gui}`).

## Workspace Crate & Package Boundaries

| Crate / Package / App | Role | Key Dependencies |
|---|---|---|
| `crossagents-core` (`crates/core`) | Pure domain model (`Agent`, `Run`, `Task`, `Account`, `Device`, `Event`, `EventKind`), `Store` / `Driver` traits, env scrubbing (`is_inherited_account_env_key`), process/job-object helpers | Zero internal workspace dependencies |
| `crossagents-api-types` (`crates/api-types`) | Hub REST/SSE request & response DTOs and `ts-rs` TypeScript binding exports (`packages/protocol/bindings/`) | `crossagents-core` (`ts` feature) |
| `crossagents-store-sqlite` (`crates/store-sqlite`) | SQLite persistence implementing `crossagents_core::Store` via `sqlx` | `crossagents-core` |
| `crossagents-drivers` (`crates/drivers`) | Native and ACP CLI drivers, `launch` + `runtime-host` daemon management, `apply_cli_path` augmentation, `socks5_bridge` egress gateway | `crossagents-core` |
| `crossagents-plugins` (`crates/plugins`) | Built-in and directory/TOML plugin registry (`agents/`), vendor account status/quota/model readers with `ProxyAwareTtlCache` | `crossagents-core`, `crossagents-drivers` |
| `crossagents-orchestrator` (`crates/orchestrator`) | Multi-agent run pipeline, task worktrees, claims, verification gates, handoffs, landing/apply | `crossagents-core` |
| `crossagents-link` (`crates/link`) | Hole-punched QUIC transport over `iroh` (`serve` on hub, `forward` on client) with invite redemption and token gating | `iroh` (zero internal workspace dependencies) |
| `crossagents-hub` (`crates/hub`) | Stateful daemon organized into 7 domains (`accounts/`, `api/`, `network/`, `plugins/`, `runtime/`, `transport/`, `workspace/`) | All domain/infra crates above |
| `crossagents-cli` (`crates/cli`) | `crossagents` binary: CLI client, `hub run` / `hub start`, `mcp` server, `runtime-host` | Workspace crates |
| `crossagents-mock-agent` (`crates/mock-agent`) | Scriptable mock agent (`stream-json`, `app-server`, `acp`) and hub integration test suite | `crossagents-hub`, `crossagents-api-types` |
| `@crossagents/protocol` (`packages/protocol`) | Shared TypeScript protocol type exports (`AccountQuota`, `ModelSelection`, `PluginInfo`) from generated `packages/protocol/bindings/` | Generated `bindings/` only (zero React, DOM, Tauri, `apps/*`, `core`) |
| `@crossagents/core` (`packages/core`) | Pure TypeScript domain & `PlatformHost` port contract (`host.ts`: `createBrowserHost()`, `createMemoryHost()`, `defaultCapabilitiesFor()`, 4-layer `modelPicker.ts`) | `@crossagents/protocol` only (zero React, DOM globals, Tauri, `apps/*`) |
| `apps/desktop` | Tauri desktop host (`src-tauri/`), platform adapter (`src/host.ts`), frontend and installer build entry (local hub switch, direct/iroh tunnel, native paths, desktop notices, window commands) | Shared GUI, `@crossagents/core` |
| `apps/mobile` | Android Tauri host (`src-tauri/`), platform adapter (`src/host.ts`), Kotlin keep-alive and updater (`android-src/`), Android build and manifest patching | Shared GUI, `@crossagents/core`, `crossagents-link-wasm` |
| `apps/web` | Browser/PWA host, platform adapter (`src/host.ts`), PWA frontend build and WASM asset splitting (`iroh-wasm` transport, Web Push notifications) | Shared GUI, `@crossagents/core`, `packages/link-wasm` |
| `apps/gui` | Shared React + Vite + TypeScript client UI and shared development tooling, selecting `activeHost` via `src/platform/host.ts` | `@crossagents/{protocol,core}`, public host adapters, generated WASM bindings |
| `crates/link-wasm` | Standalone Rust workspace for the shared QUIC HTTP protocol and browser WASM transport | `crossagents-link` without native features |
| `packages/link-wasm` | Browser bindings contract and generated `wasm-bindgen` package (`pkg/`) | `crates/link-wasm` |

## Hub Domain Layout (`crates/hub/src/`)

`crates/hub/src/` is decomposed into 7 focused domains alongside `lib.rs`, `paths.rs`, `data_format.rs`, and `shadow.rs`:

1. **`api/`**: `axum` REST/SSE routes bound to `127.0.0.1` (`agents/{mod,settings}.rs`, `runs.rs`, `works.rs`, `files.rs`, `git_graph.rs`, `accounts.rs`, `network.rs`, `plugins.rs`, `devices.rs`, `terminal.rs`, `transcript.rs`, `events.rs`, `background.rs`, `bytes.rs`, `system.rs`, `error.rs`).
2. **`runtime/`**: Session lifecycle, inbox/delivery queuing, streaming, rules, resume, collab/rounds, and notifications.
3. **`accounts/`**: Multi-account CRUD, login, model catalogs, status/quota polling, risk/judge rules, and per-account egress policies.
4. **`network/`**: Hub-wide proxy configuration (`mod.rs`) and candidate discovery (`egress.rs`).
5. **`plugins/`**: CLI probing, model refresh, install/upgrade, version gates, and self-check.
6. **`transport/`**: `iroh` link server (`link.rs`), device tokens (`devices.rs`, `identity.rs`), Web Push (`web_push.rs`), and route access control (`access.rs`, `guard.rs`).
7. **`workspace/`**: Terminal PTYs, built-in browser relay, attachments/media/images, snapshot/trace, and cost/usage metering.

## Hub Topology: Pure Clients, REST/SSE, and Remote Links

```
Desktop / Mobile / Web Pure Clients ──(HTTP Bearer + SSE /v1/events, or iroh QUIC / iroh-wasm)──▶ Hub (127.0.0.1:<port>)
                                                                                                         │
CLI (`crossagents`) ──────────────────(HTTP Bearer + SSE /v1/events)─────────────────────────────────────┤
                                                                                                         ▼
                                                                                              Runtime & Orchestrator
                                                                                                         │
                                                                                                         ▼
                                                                                          Drivers + runtime-host + Vendor CLIs
```

- **Local API (`crates/hub/src/api/`)**: `axum` server bound to loopback (`127.0.0.1`). Clients authenticate with Bearer tokens (hub master/read tokens for local CLI administration, `Grant::Device` tokens for pure clients, or scoped `Grant::Agent` tokens). Live state updates stream over Server-Sent Events at `/v1/events`.
- **Pure-Client Desktop Architecture**: Desktop (`apps/desktop/src-tauri`), Mobile (`apps/mobile`), and Web (`apps/web`) all operate as uniform pure clients authenticated via OS-keyring / paired `Grant::Device` tokens. Optional local Hub start/stop/connect controls on Desktop live in an isolated leaf module (`apps/desktop/src-tauri/src/local_hub_switch/mod.rs`) that mints a standard `Grant::Device` credential into the shared host pool rather than reading disk master tokens during normal API requests.
- **Data Format Versioning (`crates/hub/src/data_format.rs`)**: `<home>/data-format` records `DATA_FORMAT` (`2`). On startup, if existing data lacks the matching marker, the hub stops background agents, moves incompatible data to `<home>-backup-<YYYYMMDD-HHMMSS>`, and initializes fresh state while preserving `bin`, `hub.lock`, `config.toml`, `network.json`, and `egress-proxies.json`.
- **Remote Tunneling & P2P**:
  - `crossagents-link` runs an `iroh` endpoint (`<home>/link.key` + `<home>/link.json`) that punches NATs or falls back to relays. Native clients connect over `iroh` QUIC and Web/PWA clients connect via `iroh-wasm`; every stream begins with a JSON `Hello` (`tunnel` with a `Grant::Device` token or `redeem` with a one-time pairing code) verified by `Gate` before bridging bytes to the hub's loopback port.

## Solo and team session domains

The Hub persists each session's immutable product identity in SQLite. A solo session has no work group. A team session receives its work-group owner when the group is created or the session is added to its roster. Round and task execution rights come from the group's persisted roster and current execution claim.

The shared GUI and CLI create solo chats through `POST /v1/agents`. The Teams entry creates dedicated team sessions through `POST /v1/team-agents` and starts a work group through `POST /v1/works`. Additional rounds start within that group. The Hub grants MCP-capable solo sessions a browser-only credential and binds team credentials to their owning work group and current execution. The Hub checks the persisted session domain, work and execution before authorizing tools. Stopping, moving, replacing or losing the session revokes the credential. A successfully adopted process retains its matching credential. User-configured MCP servers stay in the driver session configuration.

The migration preserves existing session and work IDs, assigns old ungrouped rounds a persistent group, preserves historical source-chat links and closes outstanding conversion proposals. A session with ambiguous historical membership retains all historical references. Its live ownership follows the active execution claim or, absent one, the most recent existing group. Team notes are scoped to the author's group. Historical notes without an identifiable owner remain visible to the person.

## Unified Proxy and Egress Control Plane

Network routing is centralized across the hub, drivers, and remote links:

1. **Configuration & Persistence (`crates/hub/src/network/mod.rs`, `crates/hub/src/network/egress.rs`)**:
   - `<home>/network.json` stores `default_proxy` (`None` = auto/system, `"direct"`, or an explicit `http(s)://` / `socks5://` URL) and `cn_guard_providers` (defaults to `claude`, `codex`, `antigravity`).
   - `<home>/egress-proxies.json` stores user-saved proxies; `/v1/egress/candidates` discovers direct, system, local-port, and saved exits.
   - Account-level `proxy` overrides the hub default; account `egress` (`EgressPolicy::ProxyOnly` vs `AllowDirect`) defaults to `ProxyOnly` for `claude`, `codex`, and `antigravity`.
2. **Loopback Egress Gateway (`crates/drivers/src/socks5_bridge.rs`)**:
   - `resolve_cli_proxy` and `rewrite_proxy_env` spawn per-upstream loopback HTTP listeners (`127.0.0.1:<port>`) protected by random per-bridge Basic auth (`http://ca:<token>@127.0.0.1:<port>`).
   - This allows CLIs without native `socks5://` support to traverse SOCKS5 upstreams and keeps real upstream proxy credentials in memory rather than in child environments, `Bash` subshells, logs, or `runtime-host` spec files.
3. **Loopback Bypass & Fail-Closed Guard**:
   - `crossagents mcp` uses `.no_proxy()` when calling the local hub.
   - `NetworkService::enforce_cn_guard` verifies the resolved exit IP before starting protected providers, failing closed if the exit resolves to `CN` or if an explicit proxy cannot be verified.

## Multi-Platform Frontend Architecture (`packages/*` + `apps/*`)

Shared logic and host contracts live in framework-free packages. Each application owns its host adapter, platform build entry and (where applicable) native Tauri project.

- **`packages/protocol`**: Shared generated domain type exports (`AccountQuota`, `ModelSelection`, `PluginInfo`) from `packages/protocol/bindings/`.
- **`packages/core`**: Pure domain modules (`modelPicker.ts`) and the `PlatformHost` port abstraction (`host.ts`: `HostKind`, `HostCapabilities`, `TransportMode`, `StoragePort`, `ClipboardPort`, `OpenExternalPort`, `NotifyPort`, `createBrowserHost()`, `createMemoryHost()`, `defaultCapabilitiesFor()`).
- **`apps/{desktop,mobile,web}/src/host.ts`**: Thin target-specific `PlatformHost` wrappers around `createBrowserHost()` wired into `apps/gui/src/platform/host.ts` (`resolvePlatformHost(target)`, `activeHost`) and re-exported by `apps/gui/src/platform/index.ts`.
- **`apps/{desktop,mobile,web}/package.json`**: Platform builds consume the shared GUI project through Vite and write to each application's `dist/`. Native Tauri projects are located in the owning desktop and mobile applications.
- **`crates/link-wasm` and `packages/link-wasm`**: The Rust WASM workspace owns the transport implementation and lockfile, and the shared package receives its generated browser bindings. The Android native client also uses its protocol implementation.
- **`apps/gui/src/`**:
  - `styles/tokens.css`: Single source of truth for typography, colors (light and dark themes via `:root` / `[data-theme]`), 5 font sizes (`12`/`13`/`14`/`16`/`20`), spacing scale (`4`/`8`/`12`/`16`/`24`/`32`/`48`), and radii (`6`/`10`/`16`/pill).
  - `platform/`: Breakpoint (`720` and `1180` `@container app` queries), touch/viewport, and `PlatformHost` selection (`tauri` vs `android` vs `web`/`pwa`).
  - `api.ts`, `hub.ts`, `session.ts`, `workspace.ts`, `outbox.ts`, `remote/`: Data access, multi-host pool, and transport layer (no UI components).
  - `app/` & `features/<area>/<Name>Page.tsx`: App shell, routing, and page composition (the only UI layer permitted to fetch data).
  - `ui/`: Reusable presentational components driven strictly by props and CSS Modules (`.module.css`).

## 8-Axis CI Anti-Rot Guard (`scripts/arch-guard.mjs`)

Every PR and `main` push enforces architectural invariants via `node scripts/arch-guard.mjs` (plus `apps/gui/scripts/ui-metrics.mjs`, `architectureGuards.test.ts`, and `repoHygieneGuards.test.ts`):

1. **Axis 1 (Boundaries & Coupling)**: Rust 10-crate DAG (`crossagents-core` and `crossagents-link` isolated, plus resurrection guard against deleted subordinate-node crates), TS Tarjan SCC cycles, public barrel encapsulation, **multi-platform monorepo layer boundaries** (`packages/{protocol,core}` + `apps/{desktop,mobile,web}`), GUI `ui/ -> shell/` and `features/ -> views/` layer checks, `crates/hub/src/` 7-domain `pub(super)` encapsulation, and TS fan-out/fan-in budgets.
2. **Axis 2 (Size & Export Budgets)**: Down-only ratchets on Rust (> 650 LOC) and TS (> 500 LOC) file sizes and TS export counts (> 12).
3. **Axis 3 (Parity, Types, IPC & Dead Code)**: Axum (`crates/hub/src/`) ↔ `apps/gui/src/api.ts` route/verb parity, TS → Rust Tauri IPC command/parameter contract checks and typed command signature guards (no raw `serde_json::Value` in `remote/` or `#[tauri::command]` signatures), zero legacy compatibility shims, TS type escape hatch ratchets (`any`, `@ts-ignore`, `@ts-expect-error`, `as unknown as`), and TS/CSS orphan file detection.
4. **Axis 4 (Runtime, Concurrency & React-19)**: No naked `reqwest::Client::new()`, production `.unwrap()`/`.expect()` ratchets, no `.reset()`/`.resetAll()` in event callbacks, React 19 `useSyncExternalStore` subscribe stability, `floating.ts` `window.innerHeight` guard, and Cargo Clippy deny lints.
5. **Axis 5 (Data & Migration Safety)**: Immutable SQLite migration SHA-256 locks and `WHERE json_extract` ratchet.
6. **Axis 6 (Cross-Platform UI, CSP & Copy)**: No legacy `phone.css`/`mobile.css`, strict CSP in `apps/gui/index.html`, no persistent `will-change: transform` in `AppShell.module.css`, and banned legacy subordinate-node copy guard.
7. **Axis 7 (Test Pyramid & Hygiene)**: `crates/mock-agent/tests` file/LOC ceiling, tracked binary size limit, and top-level root allowlist guard (`scripts/arch-ratchet.json`).
8. **Axis 8 (Baseline Test Pyramid & CI Wiring)**: Presence of required contract and real-Hub E2E test suites (`hub_purify.rs`, `remote/tests.rs`, `apps/mobile/src-tauri/src/pool.rs`, `hostScope.test.ts`, `slotMachine.test.ts`, `remoteBridge.test.ts`, `e2e-multihost.mjs`, `e2e-real-hub.mjs`, `arch-guard.test.mjs`, `scripts/arch-guard/arch-guard.test.mjs`), `apps/gui/package.json` test/E2E script wiring, and `.github/workflows/ci.yml` full-crate & multi-platform CI coverage (including each platform npm build entry). The layout guard requires the canonical host projects and rejects the retired directory structure.

### Project execution

`crossagents.toml` declares the run's environment and resource paths. A checkout with no
execution configuration gets an empty resource set. File names such as `Cargo.toml` and
`package.json` carry no special meaning to the executor.

```toml
[run.env]
OUTPUT_DIR = "{checkout}/dist"

[resources]
assets = { path = "{checkout}/dist", access = "exclusive" }
```

The hub acquires declared resources before acceptance checks. Agents can acquire the same
resource explicitly with `crossagents exec --resource assets -- npm run build`. A nested
executor is covered by the outer executor only while it belongs to its supervised process
tree and requests resources at the same or weaker access. Independent processes always
contend for OS file locks. Runtime and build commands are selected by the project.

### Keeping a round open for discussion

The lead calls `run_wait` when the person explicitly requests an open discussion round and
all tasks have settled. The run's continuation checkpoint persists `waiting_user` and the
person's reason. The round stays open, and the continuation clock and idle settlement honor
the checkpoint without spending wakeups. The setting is local to this round and survives
changes to whether periodic continuation is enabled. Discussion turns leave it in place.
When the person instructs the lead to proceed, `run_resume` re-arms the ordinary continuation
allowance once. Landing and closing leave the wait through their usual verification and
permission gates. An automation breaker still requires the person's reset.
