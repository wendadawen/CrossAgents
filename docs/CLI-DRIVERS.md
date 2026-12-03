# CLI Drivers, Launching, and Account Isolation

CrossAgents connects to vendor coding CLIs through `crates/drivers` and manages vendor accounts and credentials through `crates/core`, `crates/plugins`, and `crates/hub/src/accounts/`.

## Built-in CLI Drivers (`crates/drivers/src/`)

| Driver | Module | Target CLI / Protocol | Process Model |
|---|---|---|---|
| `claude-native` | `claude_native` | Claude Code `stream-json` control protocol | One persistent process per session (`DialectCaps` + `StreamJsonHooks`) |
| `codebuddy-native` | `codebuddy_native` | CodeBuddy CLI over `stream-json` (`Flavor::Codebuddy`) | Shares `ClaudeNativeDriver::with_dialect` (`replays_on_resume = true`, `steer = false`, `supports_context_usage = false`) |
| `codex-native` | `codex_native` | `codex app-server` JSON-RPC | One process per profile, threads per session |
| `cursor-native` | `cursor_native` | Cursor `agent -p` / `agent acp` | Headless per-turn processes or session ACP, resumed by protocol-specific ID |
| `antigravity-native` | `antigravity_native` | Antigravity `agy` `stream-json` | One process per session, resumed by conversation ID |
| `acp-generic` | `acp` | Any Agent Client Protocol (ACP) agent | One process per session; usable from `config.toml` or custom `plugin.toml` without Rust changes |

### `claude_native` Dialect Abstraction

`crates/drivers/src/claude_native/dialect.rs` keeps `claude_native` decoupled from sibling drivers:

- **`DialectCaps`**: Static per-flavor capability matrix controlling mid-turn `steer`, `get_context_usage`, and resume history replay.
- **`StreamJsonHooks`**: Trait implemented by `ClaudeHooks` (default) and `codebuddy_native` to inject transcript adoption (`adopt_transcript`), environment scrubbing (`prepare_env`), and custom transcript forking (`fork_transcript`).

### CodeBuddy local execution and sandboxes

The standalone CodeBuddy Code package runs locally, using the signed-in machine's account. CrossAgents starts `codebuddy -p --input-format stream-json --output-format stream-json` as a host process and handles tool approvals over the control protocol. It does not pass `--sandbox` or launch a container.

The package's [official quick start](https://www.npmjs.com/package/@tencent-ai/codebuddy-code) installs it with `npm install -g @tencent-ai/codebuddy-code` and runs `codebuddy` in the project directory. CodeBuddy 2.187.0's `--help` lists ordinary interactive and print/stream-json modes separately from `--sandbox [url]`: `container` requires Docker or Podman, while a full E2B API URL uses a remote sandbox. These are opt-in execution modes. CodeBuddy's `--permission-mode` controls CLI approvals independently of sandbox selection.

Verified on macOS with CodeBuddy 2.187.0: `docker info` returned exit 1 because the Docker socket did not exist, while a local print/stream-json process with an empty temporary config, no session persistence, and no tools returned a successful `initialize` control response. No prompt was sent. The package declares optional native sandbox binaries for macOS and Linux (arm64 and x64) and Windows (x64). This test establishes the local macOS protocol handshake; container use, Windows/Linux runtime behavior, and remote E2B operation were not exercised.

## Process Launching & `PATH` Augmentation

- **`launch` and `runtime-host` (`crates/drivers/src/launch.rs`, `crates/drivers/src/host/`)**:
  - Sessions that may outlive hub restarts (those carrying an `owner` spec) run inside a detached `crossagents runtime-host` process rather than as direct hub children, enabling session adoption after a hub restart.
  - Direct children on Windows are placed inside a Windows Job Object owned by the hub so child trees terminate cleanly with the hub.
- **`PATH` Augmentation (`crates/drivers/src/process/`)**:
  - Desktop/daemon environments often start with a minimal `PATH`. `apply_cli_path`, `apply_cli_path_with_env`, and `ensure_cli_path_in_env` augment `PATH` with discovered CLI/toolchain locations across `locate`, `install`, `launch`, `host::serve`, and `accounts` probes.

### Cursor MCP and session permissions

The Cursor driver's static MCP capability describes server discovery and mounting. Cursor's headless CLI may still reject individual tool calls. On macOS and Linux, Guard and Deny retain the existing sandbox. Inherited/default bypass also uses headless. A new MCP-equipped session uses native ACP only when its effective permission is bypass and the person has explicitly stored that choice for the agent. ACP has no verified equivalent of the headless sandbox. The Hub's collaboration tools remain scoped to owned team sessions. Solo sessions can mount the Hub's browser tools and separately configured MCP servers.

Cursor ACP session IDs are stored with the `cursor-acp:` protocol prefix. The Hub passes current server configuration and credentials when resuming through ACP. Continuing an ACP conversation still requires effective and explicit bypass. Unprefixed IDs retain headless behavior, including after a permission change. The roster reports protocol eligibility and limitations using the effective Hub policy and persisted identity. Eligibility alone does not prove a CLI login, successful tool invocation or vendor resume. An ACP identity is unavailable in the terminal resume-command feature until interoperability is verified.

On macOS on 2026-12-03, Cursor CLI `2026.12.02-8b70b6c` was tested in a temporary workspace with a synthetic read-only MCP probe. Headless discovery reached `tools/list` and returned the tool schema, but the call reported `User rejected MCP` and the probe never received `tools/call`. In a separate native `agent acp` dialogue, the CLI advertised `loadSession: true` in `initialize`, accepted session-specific `mcpServers` in `session/new`, and issued `session/request_permission`. The test client selected the CLI-provided `Allow once` for the synthetic probe, and the probe received a successful `tools/call`. No human approval or real Hub permission handler was exercised in that CLI probe.

A change in the personal Cursor configuration hash was observed during testing. Further live CLI tests were stopped because a separately authenticated test home was unavailable. Real Cursor-to-Hub calls, actual user/Hub approval and a real vendor `session/load` in a new CLI process remain unverified. The real Hub with a mock Cursor subprocess covers protocol selection, mounted server boundaries, ACP permissions and load versus historical headless IDs. Driver tests also cover rotated per-session MCP configuration.

### Antigravity collaboration tools

Antigravity agy 1.5.21 reads MCP servers from `~/.gemini/config/mcp_config.json`. CrossAgents registers its own server there under a file lock and updates the config atomically, preserving the other configured servers. Solo and team sessions use the same CrossAgents MCP transport. Solo credentials expose only the browser tools, and team credentials are bound to their work group and role. User-configured MCP servers are retained. Both headless and image-turn ACP processes inherit their own Hub URL and session token. The global entry contains only the executable, arguments and enabled state. An agy process started outside a CrossAgents session can initialize the global server but receives an empty tool list without session credentials. Other session-specific MCP providers still require configuration through agy's global file.

The built-in browser and connected Chrome tools need a desktop window connected to the session's Hub. The desktop event relay declares browser capability on its live event stream. A mobile app, PWA, web client or CLI event stream alone does not provide a browser host. A remote Hub can use a desktop window connected to that Hub. Page loads use the desktop's browser network, which can differ from an agent's shell or Git network.

## Account Management & Isolation

CrossAgents isolates agent runs from user shell profiles, third-party config switchers, and personal CLI directories.

### Multi-Account vs. Machine-Login Vendors

`GET /v1/plugins` reports `multi_account` on each plugin (`false` for machine-login vendors and account-less plugins; the GUI hides "Add Account" when `false`):

| Class | Vendors | Storage & Behavior |
|---|---|---|
| **Multi-account** (`multi_account: true`) | Claude, Codex | Each account owns an isolated CrossAgents directory under `<data>/accounts/<id>/`. Default CLI directories (`~/.claude`, `~/.codex`) are never registered as accounts. |
| **Machine-login only** (`multi_account: false`) | Antigravity, Cursor, CodeBuddy | Exactly one account backed by the vendor's local machine login (labeled `本机登录`), auto-registered by `Accounts::detect_defaults`. Adding a second account is rejected (`409`: `<vendor> 只能用本机登录，不支持多账号`). |

- **Unbound Multi-Account Agents**: When an agent for Claude or Codex does not specify an account, `Accounts::preferred_account_id` selects a logged-in, non-paused account first. If no account exists for that vendor, startup is refused (`先在 设置 → 账号 里登录一个 <vendor> 账号`).
- **Unregistered providers**: Retained account and session records remain in storage. Quota and network overviews only show registered providers. Removing an account explicitly removes its record and, for relay accounts, its CrossAgents API key. Account home directories and transcripts are retained.
- **Status Caching**: All five account providers in `crates/plugins/src/` use `ProxyAwareTtlCache` keyed by `(home, effective_proxy)` and expose `forget_status` so proxy or credential changes invalidate stale status immediately.

### Inherited Environment Scrubbing

Before launching any account-scoped CLI process (`launch`, login flows, status/quota/model probes, self-check), CrossAgents removes inherited vendor routing, credential, and config-directory environment variables via `crossagents_core::is_inherited_account_env_key` (`crates/core/src/account.rs`) before applying the account's own environment:

- Scrubbed keys include `ANTHROPIC_*`, `CLAUDE_CONFIG_DIR`, `CLAUDE_CODE_USE_BEDROCK`, `CLAUDE_CODE_USE_VERTEX`, `CLAUDE_CODE_USE_FOUNDRY`, `CLAUDE_CODE_OAUTH_TOKEN`, `OPENAI_API_KEY`, `OPENAI_BASE_URL`, `OPENAI_API_BASE`, `OPENAI_ORG_ID`, `OPENAI_ORGANIZATION`, `CODEX_HOME`, `CODEX_API_KEY`, and `CROSSAGENTS_RELAY_*` (matched case-insensitively).
- Terminal resume commands generated by the hub prepend `env -u ...` (POSIX) or `Remove-Item Env:...` (PowerShell) using `terminal_unset_names` before exporting the account's variables.
- Proxy variables are managed separately by the egress control plane, and machine-login variables (`CODEBUDDY_*`, `CURSOR_*`, `HOME`, `XDG_*`) are left intact.

### Relay / API Accounts (Claude & Codex)

- Claude and Codex support API/relay accounts (`Account.api = { base_url, key_hint, models }`); other providers reject `api` payloads with `409`.
- The secret key is stored only on the hub host in `<account_home>/.crossagents-api-key` (`API_KEY_FILE`) with `0600` Unix permissions and never appears in REST responses, SSE events, logs, or `packages/protocol/bindings/`. Only `key_hint` (the last 4 characters when key length ≥ 8) is exposed.
- **Claude**: Sets `ANTHROPIC_BASE_URL` and `ANTHROPIC_AUTH_TOKEN` while keeping `CLAUDE_CONFIG_DIR` pointed at the account directory.
- **Codex**: Passes `CROSSAGENTS_RELAY_BASE_URL` and `CROSSAGENTS_RELAY_KEY`; the Codex driver translates these into `-c model_providers.crossagents_relay.*` referencing `env_key` so the secret never enters `argv`.
- **Status & Models**: Relay accounts report `logged_in: true` (`auth_mode: "api_key"`) with no plan or rate-limit windows; when `models` is non-empty, it defines the selectable models for agents on that account.
