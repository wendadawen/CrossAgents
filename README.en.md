<div align="center">
  <img src="docs/brand/crossagents-mark.svg" width="64" height="64" alt="CrossAgents" />
  <h1>CrossAgents</h1>
  <p>Manage AI coding tools across all your computers, and control them anywhere from desktop, phone, or browser.</p>
  <p>
    <a href="README.md">简体中文</a> ·
    <a href="https://github.com/wendadawen/CrossAgents/releases/latest">Download Releases</a> ·
    <a href="https://wendadawen.github.io/CrossAgents/">Open Web / iOS App</a>
  </p>
</div>

## Highlights

- **Unified Multi-Machine Control**: Use one machine as your central hub to manage AI coding CLIs and repositories across macOS, Windows, and Linux.
- **Major Coding CLIs Built In**: Supports Claude Code, Codex, Cursor CLI, Antigravity, Qoder, and CodeBuddy with account isolation, relay/API accounts, per-account proxy, and quota tracking.
- **Solo Chat & Multi-Agent Teams**: Chat directly or dispatch team runs with planning, parallel coding, verification, and manual merge approval.
- **5 Platforms, Zero VPN Setup**: macOS, Windows, Android, iOS, and Web share one unified interface connected over end-to-end encrypted pairing codes or QR scan.

## Downloads

Installers are published on [GitHub Releases](https://github.com/wendadawen/CrossAgents/releases/latest) (`.sig`, `.app.tar.gz`, and `latest.json` are for auto-updates only):

| Platform | Package / URL |
|---|---|
| **macOS** (Apple Silicon) | `CrossAgents-Tauri-<version>-arm64.dmg` |
| **Windows** (x64) | `CrossAgents-Tauri-<version>-x64-setup.exe` |
| **Linux** (x64 / arm64) | `CrossAgents-Headless-<version>-linux-{x64,arm64}.tar.gz` |
| **Android** | `CrossAgents-Android-<version>-arm64.apk` |
| **iOS / Browser** | [wendadawen.github.io/CrossAgents](https://wendadawen.github.io/CrossAgents/) (Safari → **Add to Home Screen**) |

## Quick Start

1. **Start a Center Hub**
   - Desktop: **Settings → Connection → Share This Machine → Turn On → Generate Pairing Code**.
   - Linux headless: `crossagents hub start && crossagents link on && crossagents link invite`
2. **Join Other Machines** *(optional)*
   - Desktop: **Settings → Connection → Connect to Host** and paste the code.
   - Linux: `crossagents node join "ca1-your-code"` (later reconnect with `crossagents node up`).
3. **Control from Phone or Browser**
   - Open the Android app or Web URL and scan the QR code. Promote a device under **Settings → Devices** if you need remote terminal or admin controls.

## Development

Requires Rust ([`rust-toolchain.toml`](rust-toolchain.toml)) and Node.js 24:

```sh
cargo check --workspace --tests --locked
node scripts/arch-guard.mjs --require-cargo
cd apps/gui && npm ci && npm run preview:mock
```

## Docs

- [Architecture](docs/ARCHITECTURE.md) · [Development](docs/DEVELOPMENT.md) · [CLI Drivers](docs/CLI-DRIVERS.md) · [Security Model](docs/SECURITY-MODEL.md) · [Changelog](CHANGELOG.md)

## License

[Apache License 2.0](LICENSE) — see [NOTICE](NOTICE) (upstream attribution: `Copyright 2026 L1nkkkk`).
