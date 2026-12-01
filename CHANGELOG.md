# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- Open-source community governance files (`CONTRIBUTING.md`, `SECURITY.md`, `CODE_OF_CONDUCT.md`, `CHANGELOG.md`), GitHub issue/PR templates, and evergreen documentation links in `README.md` / `README.en.md`.
- Workspace and standalone crate metadata (`description`, `license`, `repository`, `homepage`).
- Lightweight PR CI quality gate (`.github/workflows/ci.yml`) checking Rust workspace compilation, Clippy, `ts-rs` binding sync (`bindings/`), and GUI typecheck/tests.

### Changed

- Decoupled desktop (`Release`) and Android (`Android APK`) release workflows from every push to `main` so releases publish only on `v*` tags or manual `workflow_dispatch`.
- Made `.githooks` automatic version bumping opt-in via `AUTO_BUMP=1` (off by default for normal commits and PRs).

## [0.3.76] — 2026-12-01 (0.3.x Series Summary)

### Architecture & Core Capabilities

- **Central Hub + Remote Nodes**: `crossagents-hub` owns local state (`crossagents-store-sqlite`), HTTP/SSE API (`crossagents-api-types` + `ts-rs` `bindings/`), PTY terminal streaming, and worktrees; `crossagents-node` and `crossagents-node-proto` execute drivers across macOS, Windows, and Linux hosts.
- **Built-in CLI Drivers & Account Isolation**: Native protocol drivers (`claude_native`, `codex_native`, `cursor_native`, `antigravity_native`, `codebuddy_native`, `qoder_native`, and generic `acp`) via `crossagents-drivers` and `crossagents-plugins`, with multi-account management for Claude/Codex/Qoder, relay/API accounts (`.crossagents-api-key` `0600`), proxy/egress controls, and quota probing.
- **Multi-Agent Orchestration**: `crossagents-orchestrator` coordinates leader/worker runs, workspace isolation, automated verification, and user-approved landing/merging.
- **End-to-End Encrypted Remote Access**: `crossagents-link` (`iroh` QUIC hole-punching & relay) and `crossagents-link-wasm` (WASM bridge for browsers) with one-time pairing codes, QR pairing, and per-device permissions.
- **Unified 5-Platform Client**: Single React + TypeScript GUI (`apps/gui`) powering Tauri desktop apps (macOS arm64 cross-compiled on CI, Windows x64 with auto-updater), Android APK (`apps/android`), and Web / iOS PWA via GitHub Pages.
- **Clean Data-Format Baseline (`v2`)**: Consolidated SQLite schema and API/event contracts, removed legacy compatibility shims, isolated per-conversation built-in browser/background panels, and enforced GUI metric ratchets (`apps/gui/scripts/ui-metrics.json`).
