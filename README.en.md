<div align="center">
  <img src="docs/brand/crossagents-mark.svg" width="72" height="72" alt="CrossAgents" />
  <h1>CrossAgents</h1>
  <p><strong>Manage AI coding tools across all your computers, and control them anywhere from desktop, phone, or browser</strong></p>
  <p>
    <a href="README.md">简体中文</a> ·
    <a href="https://github.com/wendadawen/CrossAgents/releases/latest">Download Releases</a> ·
    <a href="https://wendadawen.github.io/CrossAgents/">Open Web / iOS App</a>
  </p>
</div>

---

## What It Does

- **Unified Multi-Machine Control**: Use one machine as your central hub to manage AI coding tools and repositories across your Mac, Windows, and Linux machines in one place.
- **All Major Coding CLIs Included**: Works with Claude Code, Codex, Gemini CLI, Cursor CLI, Antigravity, Qoder, CodeBuddy, and With, with quota tracking. Claude, Codex, and Qoder accounts are signed in inside CrossAgents (multiple accounts, plus relay / API accounts); Antigravity, Cursor, and CodeBuddy use the local sign-in only.
- **Multi-Agent Collaboration**: Chat one-on-one or run coordinated tasks—use strong models to plan and review, dispatch other models to code in parallel, run automated checks, and merge when ready.
- **Same Experience Across 5 Platforms**: macOS, Windows, Android, iOS, and browser Web share one unified interface with full features (chat, orchestrated runs, files, Git diffs, usage, and lessons).
- **Direct Remote Access Out of the Box**: No public IP or extra VPN tools required—connect any device across networks using a one-time pairing code or QR scan.

## Downloads & Entry Points

Installers are published on [GitHub Releases](https://github.com/wendadawen/CrossAgents/releases/latest):

| Platform | Package / URL | Notes |
|---|---|---|
| **macOS** (Apple Silicon) | `CrossAgents-Tauri-<version>-arm64.dmg` | Full desktop app; can act as center hub or join one |
| **Windows** (x64) | `CrossAgents-Tauri-<version>-x64-setup.exe` | Full desktop app; can act as center hub or join one |
| **Linux** (x64 / arm64) | `CrossAgents-Headless-<version>-linux-x64.tar.gz` / `linux-arm64.tar.gz` | CLI binaries for servers and headless hosts |
| **Android** | `CrossAgents-Android-<version>-arm64.apk` | Mobile app with QR code pairing |
| **iOS / Any Browser** | [wendadawen.github.io/CrossAgents](https://wendadawen.github.io/CrossAgents/) | On iPhone Safari, tap **Share → Add to Home Screen** |

> Note: `.sig`, `.app.tar.gz`, and `latest.json` files on Releases are for in-app auto-updates only; you do not need to download them manually.

## Quick Start in 3 Steps

### 1. Pick One Machine as Your Center Hub

- **Mac / Windows**: Open **Settings → Connection → Share This Machine**, click **Turn On**, then click **Generate Pairing Code** (shows both text code and QR code).
- **Linux Server / VPS**: Extract the archive and run:
  ```sh
  crossagents hub start        # Start the center hub in the background
  crossagents link on          # Enable remote pairing (persists across restarts)
  crossagents link invite      # Generate a one-time pairing code
  ```

### 2. Connect Your Other Computers

- **Mac / Windows Desktop**: Open **Settings → Connection → Connect to Host**, paste the pairing code, and connect. Local AI CLIs on that machine are shared automatically.
- **Linux Host**: Join once with your pairing code (`--name` and `--cwd` are optional):
  ```sh
  crossagents node join "ca1-your-pairing-code" --name my-linux --cwd ~/projects
  ```
  Run `crossagents node up` to reconnect later, or `crossagents node status` to inspect pairing status.

### 3. Control Anywhere from Phone or Browser

- **Android**: Install the `.apk` and tap **Scan QR Code** (or paste the code).
- **iPhone / Desktop Browser**: Open [wendadawen.github.io/CrossAgents](https://wendadawen.github.io/CrossAgents/) and scan or paste your pairing code.

## Tips & License

- **Device Permissions**: Newly paired devices start with read/write access (chat, dispatch runs, edit code). To open remote terminals, change agent permissions, or manage devices from a remote client, promote that device to `admin` on your center machine under **Settings → Devices**.
- **License**: [Apache License 2.0](LICENSE) — see [NOTICE](NOTICE).
