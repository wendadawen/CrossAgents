# Security Model

## Device Pairing and Permission Levels

CrossAgents enforces least-privilege access across local clients, paired remote clients, execution nodes, agents, and extensions.

### Credential Grants (`crates/core/src/device.rs`, `crates/hub/src/access.rs`)

- **Device Levels (`DeviceLevel`)**:
  - `read`: Read-only access to status, listings, transcripts, diffs, files, search, and non-mutating `POST` operations (`/v1/.../files/resolve`, `/v1/link/webrtc/offer`).
  - `write`: Mutating conversation, run, question, avatar, reminder, and extension-tool call operations (also includes `extension/*/disable` so users can always revoke trust).
  - `admin`: Required for credentials and lifecycle-critical endpoints: device management, hub rename/shutdown, `link` toggling and invite generation, terminal routes (`/v1/terminals*`, including reads because terminal output may contain secrets), account mutations/login/egress, network/proxy configuration, plugin install/upgrade/refresh/self-check, extension `enable`/`auto-trust`, agent settings overrides, and remote node mutating `POST` routes.
- **Scoped Non-Human Tokens**:
  - **Node tokens** (`DeviceKind::Node`) can only use the node protocol channel and are rejected (`403`) on HTTP person routes.
  - **Agent session tokens** (`Grant::Agent`) can only access `/v1/me*` endpoints.
  - **Extension tool tokens** (`Grant::Extension`) are capped at `read` or `write` (never `admin`) and are explicitly barred from `POST /v1/extensions/{name}/tools/{tool}` so an extension cannot invoke tools claiming to be a human caller.

### Remote Pairing (`crates/hub/src/link.rs`, `crates/link/src/lib.rs`)

- Built-in hole punching (`iroh`) is disabled by default (`<home>/link.json`).
- Pairing generates an in-memory one-time invite whose SHA-256 secret hash is stored with a 30-minute TTL (`INVITE_TTL_MINUTES = 30`, max `16` pending invites); invites do not persist across hub restarts.
- `crossagents-link`'s `Gate` validates either an active invite (`redeem`) or a previously issued device bearer token (`tunnel`) on the stream's opening JSON `Hello` line before forwarding any byte to the hub's loopback port.

## Desktop Route Allowlist (`apps/gui/shared/hub-routes.json`)

The Tauri desktop backend proxies REST calls from the WebView to the hub through `hub_request` (`apps/gui/src-tauri/src/main.rs`), enforcing two checks:

1. The path must start with `/v1/`, preserve the hub's origin, and contain no URL fragment.
2. `(method, path)` must match an entry in [`apps/gui/shared/hub-routes.json`](../apps/gui/shared/hub-routes.json), which is compiled into `apps/gui/src-tauri/src/routes.rs`.

Routes outside the allowlist (such as `/v1/shutdown`, raw `/v1/events`, `/v1/agents/*/token`, and `/v1/terminals/*/output`) are rejected by the Tauri host; streaming channels use dedicated, audited Tauri commands.

## Secret Handling and Egress Guardrails

- **API / Relay Keys**: `write_api_key` (`crates/core/src/account.rs`) writes `<account_home>/.crossagents-api-key` atomically via a temporary sibling file opened with `0600` permissions on Unix. Keys never appear in `Account` serialization, API responses, SSE events, `bindings/`, or CLI `argv`.
- **Proxy Credential Redaction**: `redact_proxy_url` (`crates/drivers/src/process.rs`) masks embedded credentials (`http://user:***@host:port`) in logs, UI labels, and error strings. `crates/drivers/src/socks5_bridge.rs` keeps upstream SOCKS5 and authenticated HTTP proxy credentials inside hub/bridge memory and exposes only a per-bridge random-credential loopback HTTP URL to child CLIs.
- **Fail-Closed CN Guard (`crates/hub/src/network.rs`)**: Before starting sessions or self-checks for protected providers (`claude`, `codex`, `antigravity` by default), `NetworkService::enforce_cn_guard` probes the active route's public exit IP. It blocks launch if the exit country resolves to mainland China (`CN`) or if an explicit proxy URL fails verification (unreachable port, bad credentials, or dead upstream), preventing accidental direct-IP exposure.

## Tauri WebView Capability & CSP Posture

- **Content Security Policy (`apps/gui/index.html`)**: Production builds enforce `default-src 'self'; script-src 'self' crossagents-ext:; style-src 'self' crossagents-ext: 'unsafe-inline'; img-src 'self' crossagents-ext: data:; font-src 'self' crossagents-ext: data:; connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'none'`.
- **Window & IPC Isolation (`apps/gui/src-tauri/src/main.rs`)**:
  - `invoke_handler` rejects Tauri IPC calls from any webview whose label is not `"main"`.
  - `on_navigation` restricts top-level navigation to `tauri://localhost` / `http://tauri.localhost` (and `http://localhost:1420` in debug builds only).
  - `on_new_window` denies in-app new windows and opens external `http`/`https` URLs (without embedded userinfo and excluding internal `.localhost` origins) via `tauri-plugin-opener` with `open_js_links_on_click(false)`.
- **Extension Isolation (`apps/gui/src-tauri/src/extensions.rs`)**:
  - The `crossagents-ext:` custom protocol validates strict extension name (`^[a-z][a-z0-9-]*$`) and fingerprint (`^[A-Za-z0-9_-]+$`) segments, rejects path traversal (`..`, `/`, `\`, `:`, `\0`), and serves assets with `X-Content-Type-Options: nosniff`.
  - A `--safe-mode` flag or leftover `extension-loading` crash marker automatically disables extensions on startup.
