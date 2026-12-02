# Security Model

## Device Pairing and Permission Levels

CrossAgents enforces least-privilege access uniformly across all pure clients (desktop, mobile, web) and agents.

### Credential Grants (`crates/core/src/device.rs`, `crates/hub/src/transport/access.rs`)

- **Device Levels (`DeviceLevel`)**:
  - `read`: Read-only access to status, listings, transcripts, diffs, files, search, and non-mutating `POST` operations (`/v1/.../files/resolve`, `/v1/devices/self/name`).
  - `write`: Mutating conversation, run, question, and reminder operations.
  - `admin`: Required for credentials and lifecycle-critical endpoints: device management (`POST /v1/devices`, `POST /v1/devices/{id}/level`, `DELETE /v1/devices/{id}`), hub rename (`POST /v1/hub/name`), `link` toggling and invite generation, terminal routes (`/v1/terminals*`, including reads because terminal output may contain secrets), account mutations/login/egress, network/proxy configuration, plugin install/upgrade/refresh/self-check, and agent settings overrides.
- **Process Lifecycle & Scoped Non-Human Tokens**:
  - **Paired Client Tokens (`Grant::Device`)** are refused (`403`) on `POST /v1/shutdown` even at `admin` level — stopping the Hub process is restricted to the local CLI master credential (`Grant::Level(Admin)`).
  - **Agent Session Tokens (`Grant::Agent`)** can only access `/v1/me*` endpoints.

### Remote Pairing (`crates/hub/src/transport/link.rs`, `crates/link/src/proto.rs`)

- Built-in hole punching (`iroh`) is disabled by default (`<home>/link.json`).
- Pairing generates an in-memory one-time invite whose SHA-256 secret hash is stored with a 30-minute TTL (`INVITE_TTL_MINUTES = 30`, max `16` pending invites); invites do not persist across hub restarts.
- `crossagents-link`'s `Gate` validates either an active invite (`redeem`) or a previously issued device bearer token (`tunnel`) on the stream's opening JSON `Hello` line before forwarding any byte to the hub's loopback port.

## Pure-Client Desktop Proxy (`apps/gui/src-tauri/src/main.rs`)

The Tauri desktop backend is a pure client that authenticates every Hub (local or remote) with an OS-keyring `Grant::Device` bearer token:

1. `hub_request` enforces that paths start with `/v1/`, preserve the active hub's origin, contain no URL fragment, and exclude streaming endpoints (`/v1/events`, `/v1/terminals/*/output`, which use dedicated audited Tauri streaming commands).
2. Endpoint authorization is enforced centrally by the Hub (`crates/hub/src/transport/access.rs`) rather than duplicated in a static desktop route allowlist.
3. Optional local Hub start/stop/connect controls live in an isolated leaf module (`apps/gui/src-tauri/src/local_hub_switch.rs`); connecting issues a standard `Grant::Device` credential stored in the uniform host pool so normal API traffic never reads disk master tokens.

## Secret Handling and Egress Guardrails

- **API / Relay Keys**: `write_api_key` (`crates/core/src/account.rs`) writes `<account_home>/.crossagents-api-key` atomically via a temporary sibling file opened with `0600` permissions on Unix. Keys never appear in `Account` serialization, API responses, SSE events, `packages/protocol/bindings/`, or CLI `argv`.
- **Proxy Credential Redaction**: `redact_proxy_url` (`crates/drivers/src/process.rs`) masks embedded credentials (`http://user:***@host:port`) in logs, UI labels, and error strings. `crates/drivers/src/socks5_bridge.rs` keeps upstream SOCKS5 and authenticated HTTP proxy credentials inside hub/bridge memory and exposes only a per-bridge random-credential loopback HTTP URL to child CLIs.
- **Fail-Closed CN Guard (`crates/hub/src/network.rs`)**: Before starting sessions or self-checks for protected providers (`claude`, `codex`, `antigravity` by default), `NetworkService::enforce_cn_guard` probes the active route's public exit IP. It blocks launch if the exit country resolves to mainland China (`CN`) or if an explicit proxy URL fails verification (unreachable port, bad credentials, or dead upstream), preventing accidental direct-IP exposure.

## Tauri WebView Capability & CSP Posture

- **Content Security Policy (`apps/gui/index.html`)**: Production builds enforce `default-src 'self'; script-src 'self' crossagents-ext:; style-src 'self' crossagents-ext: 'unsafe-inline'; img-src 'self' crossagents-ext: data:; font-src 'self' crossagents-ext: data:; connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'none'`.
- **Window & IPC Isolation (`apps/gui/src-tauri/src/main.rs`)**:
  - `invoke_handler` rejects Tauri IPC calls from any webview whose label is not `"main"`.
  - `on_navigation` restricts top-level navigation to `tauri://localhost` / `http://tauri.localhost` (and `http://localhost:1420` in debug builds only).
  - `on_new_window` denies in-app new windows and opens external `http`/`https` URLs (without embedded userinfo and excluding internal `.localhost` origins) via `tauri-plugin-opener` with `open_js_links_on_click(false)`.
