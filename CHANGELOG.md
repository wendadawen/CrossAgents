# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.4.0] — 2026-12-01

### Added

- Open-source community governance (`CONTRIBUTING.md`, `SECURITY.md`, `CODE_OF_CONDUCT.md`, `CHANGELOG.md`, issue/PR templates, `CODEOWNERS`) and evergreen architecture/developer docs (`docs/{ARCHITECTURE,DEVELOPMENT,CLI-DRIVERS,SECURITY-MODEL}.md`).
- 7-axis zero-dependency CI Anti-Rot Guard engine (`scripts/arch-guard.mjs` + `scripts/arch-ratchet.json`) wired into `.github/workflows/ci.yml` enforcing Rust crate DAG, TS Tarjan cycle detection, barrel encapsulation, multi-platform package isolation (Axis 1d), file size/export/fan-out budgets, 4-way API route parity, concurrency/proxy invariants, immutable SQLite migration SHA-256 locks, and strict CSP/test-pyramid guards.
- Physical multi-platform frontend layering (`packages/{protocol,core,ui}`, `PlatformHost`, thin `apps/{desktop,mobile,web}` host adapters) with decoupled 4-layer model selection (`packages/core/src/modelPicker.ts`) and live `/v1/models` API discovery.
- Cursor-grade × Apple Liquid Glass UI overhaul: concentric radii & translucent frosted glass tokens (`tokens.css`), unified single-accent palette across light/dark modes, full desktop+mobile Composer cockpit, Cursor-style left-aligned command blocks & high-density process step summaries, borderless Inspector right rail, compact Wait inbox, thumb-friendly mobile floating New Chat pill, and 3-group macOS-style Settings IA with scannable AI Services status/actions.

### Changed

- Reorganized `crates/hub/src/` into 8 cohesive domain directories (`accounts`, `api`, `network`, `nodes`, `plugins`, `runtime`, `transport`, `workspace`) and decomposed oversized modules across `api-types`, `store-sqlite`, `orchestrator`, `drivers`, and frontend `features/{browser,connection,files,home,session}`.
- Upgraded remote WebRTC transport (`PUT`/`PATCH` support, gzip passthrough, 48KB chunking, RX-aware keepalive, `slim=true` lazy tool details) and SQLite schema/concurrency (`0002_perf_and_lifecycle.sql`, persistent `last_output_at`, work archiving, hard device revocation).
- Decoupled desktop (`Release`) and Android (`Android APK`) release workflows from every push to `main` so releases publish only on `v*` tags or manual `workflow_dispatch`; made `.githooks` auto-bump opt-in (`AUTO_BUMP=1`).
- Removed self-built Extensions runtime, Avatar Gallery, legacy `phone.css`/`mobile.css` overlays, and dead endpoints; pruned bloated mock-agent integration tests by 75%.

### Fixed

- Resolved all 28 reported `v0.3.76` runtime, latency, streaming, cancel, model-picker, proxy-copy, WebRTC/mobile layout, logging, install-state, and device-revocation issues, plus missing-conversation stuck-header recovery and mobile composer parity.

## [0.3.76] — 2026-12-01 (0.3.x Series Summary)

### Architecture & Core Capabilities

- **Central Hub + Remote Nodes**: `crossagents-hub` owns local state (`crossagents-store-sqlite`), HTTP/SSE API (`crossagents-api-types` + `ts-rs` `bindings/`), PTY terminal streaming, and worktrees; `crossagents-node` and `crossagents-node-proto` execute drivers across macOS, Windows, and Linux hosts.
- **Built-in CLI Drivers & Account Isolation**: Native protocol drivers (`claude_native`, `codex_native`, `cursor_native`, `antigravity_native`, `codebuddy_native`, `qoder_native`, and generic `acp`) via `crossagents-drivers` and `crossagents-plugins`, with multi-account management for Claude/Codex/Qoder, relay/API accounts (`.crossagents-api-key` `0600`), proxy/egress controls, and quota probing.
- **Multi-Agent Orchestration**: `crossagents-orchestrator` coordinates leader/worker runs, workspace isolation, automated verification, and user-approved landing/merging.
- **End-to-End Encrypted Remote Access**: `crossagents-link` (`iroh` QUIC hole-punching & relay) and `crossagents-link-wasm` (WASM bridge for browsers) with one-time pairing codes, QR pairing, and per-device permissions.
- **Unified 5-Platform Client**: Single React + TypeScript GUI (`apps/gui`) powering Tauri desktop apps (macOS arm64 cross-compiled on CI, Windows x64 with auto-updater), Android APK (`apps/android`), and Web / iOS PWA via GitHub Pages.
- **Clean Data-Format Baseline (`v2`)**: Consolidated SQLite schema and API/event contracts, removed legacy compatibility shims, isolated per-conversation built-in browser/background panels, and enforced GUI metric ratchets (`apps/gui/scripts/ui-metrics.json`).
