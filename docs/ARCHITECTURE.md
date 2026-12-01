# CrossAgents Architecture

CrossAgents is a multi-vendor coding agent orchestrator built as a Rust workspace with a React/TypeScript frontend packaged for desktop (Tauri) and mobile/PWA targets.

## Workspace Crate Boundaries

| Crate / App | Role | Key Dependencies |
|---|---|---|
| `crossagents-core` (`crates/core`) | Pure domain model (`Agent`, `Run`, `Task`, `Account`, `Device`, `Event`, `EventKind`), `Store` / `Driver` traits, env scrubbing (`is_inherited_account_env_key`), process/job-object helpers | Zero internal workspace dependencies |
| `crossagents-api-types` (`crates/api-types`) | Hub REST/SSE request & response DTOs and `ts-rs` TypeScript binding exports (`bindings/`) | `crossagents-core` (`ts` feature) |
| `crossagents-store-sqlite` (`crates/store-sqlite`) | SQLite persistence implementing `crossagents_core::Store` via `sqlx` | `crossagents-core` |
| `crossagents-drivers` (`crates/drivers`) | Native and ACP CLI drivers, `launch` + `runtime-host` daemon management, `apply_cli_path` augmentation, `socks5_bridge` egress gateway | `crossagents-core` |
| `crossagents-plugins` (`crates/plugins`) | Built-in and directory/TOML plugin registry (`agents/`), vendor account status/quota/model readers with `ProxyAwareTtlCache` | `crossagents-core`, `crossagents-drivers` |
| `crossagents-orchestrator` (`crates/orchestrator`) | Multi-agent run pipeline, task worktrees, claims, verification gates, handoffs, landing/apply | `crossagents-core` |
| `crossagents-node-proto` (`crates/node-proto`) | Wire frames (`ToHub`, `ToNode`, `WireSpec`, `WireEvent`) for node execution | `crossagents-core` |
| `crossagents-node` (`crates/node`) | Unified execution node (`NodeService`, `RemoteDriver`, `RemoteSession`) used for both local and remote machines | `crossagents-core`, `crossagents-node-proto` |
| `crossagents-link` (`crates/link`) | Hole-punched QUIC transport over `iroh` (`serve` on hub, `forward` on client) with invite redemption and token gating | `iroh` |
| `crossagents-hub` (`crates/hub`) | Stateful daemon: HTTP/SSE API (`axum`), runtime coordinator, account/network/egress control, extension host, WebRTC DataChannel signaling, built-in node | All domain/infra crates above |
| `crossagents-cli` (`crates/cli`) | `crossagents` binary: CLI client, `hub run` / `hub start`, `mcp` server, `node run`, `runtime-host`, tool shims | Workspace crates |
| `crossagents-mock-agent` (`crates/mock-agent`) | Scriptable mock agent (`stream-json`, `app-server`, `acp`) and hub integration test suite | `crossagents-hub`, `crossagents-api-types` |
| `apps/gui` | React + Vite + TypeScript UI for Tauri desktop (`apps/gui/src-tauri`) and PWA (`dist-pwa`) | Hub REST/SSE + Tauri IPC |
| `apps/android` | Android Tauri wrapper bundling the `android` Vite target | `apps/gui` frontend |

## Hub Topology: REST, SSE, and Remote Links

```
Desktop / Browser / CLI ──(HTTP Bearer + SSE /v1/events)──▶ Hub (127.0.0.1:<port>)
                                                               │
Remote Client ──(iroh QUIC or WebRTC DataChannel)──────────────┤
                                                               ▼
Remote Node   ◀──(NodeService frames over link/transport)── Runtime & Orchestrator
                                                               │
                                                               ▼
                                                    Drivers + runtime-host + Vendor CLIs
```

- **Local API (`crates/hub/src/api/`)**: `axum` server bound to loopback (`127.0.0.1`). Clients authenticate with Bearer tokens (hub master/read tokens, device tokens, or scoped extension/agent tokens). Live state updates stream over Server-Sent Events at `/v1/events`.
- **Data Format Versioning (`crates/hub/src/data_format.rs`)**: `<home>/data-format` records `DATA_FORMAT` (`2`). On startup, if existing data lacks the matching marker, the hub stops background agents, moves incompatible data to `<home>-backup-<YYYYMMDD-HHMMSS>`, and initializes fresh state while preserving `bin`, `hub.lock`, `config.toml`, `network.json`, and `egress-proxies.json`.
- **Remote Tunneling & P2P**:
  - `crossagents-link` runs an `iroh` endpoint (`<home>/link.key` + `<home>/link.json`) that punches NATs or falls back to relays. Every stream begins with a JSON `Hello` (`tunnel` with a device token or `redeem` with a one-time pairing code) verified by `Gate` before bridging bytes to the hub's loopback port.
  - Browser/mobile clients can negotiate a WebRTC DataChannel via `POST /v1/link/webrtc/offer` (`crates/hub/src/webrtc.rs`), which proxies API calls through the same hub access-control checks.
- **Execution Nodes**: The hub delegates agent execution through `crossagents-node` (`NodeService`), so local sessions (via the built-in node) and remote `crossagents node run` daemons share one protocol and reconnect-replay mechanism.

## Unified Proxy and Egress Control Plane

Network routing is centralized across the hub, drivers, and remote links:

1. **Configuration & Persistence (`crates/hub/src/network.rs`, `crates/hub/src/egress.rs`)**:
   - `<home>/network.json` stores `default_proxy` (`None` = auto/system, `"direct"`, or an explicit `http(s)://` / `socks5://` URL) and `cn_guard_providers` (defaults to `claude`, `codex`, `antigravity`).
   - `<home>/egress-proxies.json` stores user-saved proxies; `/v1/egress/candidates` discovers direct, system, local-port, and saved exits.
   - Account-level `proxy` overrides the hub default; account `egress` (`EgressPolicy::ProxyOnly` vs `AllowDirect`) defaults to `ProxyOnly` for `claude`, `codex`, and `antigravity`.
2. **Loopback Egress Gateway (`crates/drivers/src/socks5_bridge.rs`)**:
   - `resolve_cli_proxy` and `rewrite_proxy_env` spawn per-upstream loopback HTTP listeners (`127.0.0.1:<port>`) protected by random per-bridge Basic auth (`http://ca:<token>@127.0.0.1:<port>`).
   - This allows CLIs without native `socks5://` support to traverse SOCKS5 upstreams and keeps real upstream proxy credentials in memory rather than in child environments, `Bash` subshells, logs, or `runtime-host` spec files.
3. **Loopback Bypass & Fail-Closed Guard**:
   - `crossagents mcp` uses `.no_proxy()` when calling the local hub.
   - `NetworkService::enforce_cn_guard` verifies the resolved exit IP before starting protected providers, failing closed if the exit resolves to `CN` or if an explicit proxy cannot be verified.

## Frontend Layered Architecture (`apps/gui/src/`)

The GUI is a pure client of the hub API, organized into strict layers:

- **`styles/tokens.css`**: Single source of truth for typography, colors (light and dark themes via `:root` / `[data-theme]`), 5 font sizes (`12`/`13`/`14`/`16`/`20`), spacing scale (`4`/`8`/`12`/`16`/`24`/`32`/`48`), and radii (`6`/`10`/`16`/pill).
- **`platform/`**: Breakpoint (`720` and `1180` `@container app` queries), touch/viewport, and host capability abstractions (`tauri` vs `web`/`pwa`/`android`).
- **`api.ts`, `hub.ts`, `session.ts`, `workspace.ts`, `nodes.ts`, `outbox.ts`**: Data access and transport layer (no UI components).
- **`app/` & `features/<area>/<Name>Page.tsx`**: App shell, routing, and page composition (the only UI layer permitted to fetch data).
- **`ui/`**: Reusable presentational components driven strictly by props and CSS Modules (`.module.css`).
- **Automated Ratchets**: `apps/gui/scripts/ui-metrics.mjs` and `apps/gui/scripts/ui-metrics.json` enforce non-increasing ceilings on legacy CSS, hardcoded colors/sizes, inline styles, and cross-layer imports; `apps/gui/src/lib/architectureGuards.test.ts` and `apps/gui/src/lib/repoHygieneGuards.test.ts` verify architectural invariants in CI.
