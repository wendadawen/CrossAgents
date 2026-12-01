# Contributing to CrossAgents

Thank you for your interest in contributing to CrossAgents! This guide covers the local development setup, testing workflow, TypeScript binding generation, UI rules, and pull request conventions.

## Table of Contents

- [Development Prerequisites](#development-prerequisites)
- [Repository Layout](#repository-layout)
- [Building and Running Locally](#building-and-running-locally)
- [Testing](#testing)
- [Regenerating TypeScript Bindings (`ts-rs`)](#regenerating-typescript-bindings-ts-rs)
- [GUI Architecture & Metric Ratchet](#gui-architecture--metric-ratchet)
- [Pull Request & Commit Guidelines](#pull-request--commit-guidelines)
- [Release Workflow](#release-workflow)

## Development Prerequisites

- **Rust**: Version pinned in [`rust-toolchain.toml`](rust-toolchain.toml) (`1.99`, with `rustfmt` and `clippy`).
- **Node.js**: Node 24 (`apps/gui` and repository tooling scripts).
- **Platform Tooling** (only required for native app bundles):
  - **macOS**: Xcode Command Line Tools (Apple Silicon / Intel cross-compilation supported).
  - **Windows**: MSVC Build Tools and WebView2.
  - **Android**: Java 17, Android SDK (`platform-tools`, `android-35`, `build-tools;35.0.0`), NDK 27 (`27.2.12479018`), and Rust target `aarch64-linux-android`.
  - **PWA WASM**: `clang`, `binaryen` (`wasm-opt`), `wasm-bindgen-cli` matching `apps/android/wasm/Cargo.lock`, and Rust target `wasm32-unknown-unknown`.

See [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md) for detailed per-platform setup instructions.

## Repository Layout

- `crates/`: Rust workspace (`core`, `api-types`, `store-sqlite`, `drivers`, `plugins`, `orchestrator`, `node-proto`, `node`, `link`, `hub`, `cli`, `mock-agent`).
- `bindings/`: Auto-generated TypeScript types exported from `crossagents-api-types` via `ts-rs`.
- `apps/gui/`: Unified React + TypeScript UI (`src/`) and desktop Tauri shell (`src-tauri/`).
- `apps/android/`: Native Android Tauri app (`src-tauri/`) and browser WASM `iroh` bridge (`wasm/`).
- `docs/`: Evergreen technical documentation ([Architecture](docs/ARCHITECTURE.md), [Development](docs/DEVELOPMENT.md), [CLI Drivers](docs/CLI-DRIVERS.md), [Security Model](docs/SECURITY-MODEL.md)).

## Building and Running Locally

Check that the entire Rust workspace compiles (including test targets):

```sh
cargo check --workspace --tests --locked
```

Build the headless CLI and `iroh` link binaries:

```sh
cargo build --locked -p crossagents-cli -p crossagents-link
```

Develop the GUI with mock data (no running Hub required):

```sh
cd apps/gui
npm ci
npm run preview:mock
```

Build the Tauri desktop bundle:

```sh
cd apps/gui
npm run tauri:bundle
```

## Testing

### Rust

> **Important (macOS):** Do **not** run `cargo test --workspace` or the full `crossagents-mock-agent` integration suite locally on macOS; spawning many temporary test executables triggers heavy macOS Gatekeeper scanning. Run targeted crate/unit tests locally and let Linux CI run broader checks.

Run targeted unit or integration tests:

```sh
cargo test -p <crate-name> --lib <test-filter> -- --test-threads=2
cargo test -p crossagents-api-types --lib --locked
```

Run Clippy:

```sh
cargo clippy --workspace --locked
```

### GUI

```sh
cd apps/gui
npm run typecheck
npm test
```

## Regenerating TypeScript Bindings (`ts-rs`)

`.cargo/config.toml` sets `TS_RS_EXPORT_DIR = "bindings"`. Whenever you modify types in `crates/api-types` or `ts`-enabled types in `crates/core`, regenerate the bindings and commit any updated files in `bindings/`:

```sh
cargo test -p crossagents-api-types --lib --locked
git status bindings/
```

CI verifies that `git diff --exit-code bindings/` is clean after running `cargo test -p crossagents-api-types --lib --locked`.

## GUI Architecture & Metric Ratchet

- Follow the GUI layering: data layer (`api.ts` / `hub.ts` / `session.ts`) → page composition (`features/<area>/<Name>Page.tsx`) → pure view-model functions (unit tested) → props-only presentational components with `.module.css`.
- Use design tokens from `apps/gui/src/styles/tokens.css` (`var(--...)`) rather than hardcoded colors, font sizes, or spacing.
- Breakpoints are `720` and `1180` via `@container app` container queries, aligned across `tokens.css`, `frame.css`, and `platform/breakpoints.ts`.
- **Metrics Ratchet**: `apps/gui/scripts/ui-metrics.json` enforces non-increasing ceilings on legacy patterns. `npm test` fails if any metric increases **or** if a metric decreases without updating `ui-metrics.json` in the same PR.

## Pull Request & Commit Guidelines

1. Fork the repository and create a branch from `main`.
2. Keep PRs focused and small where possible.
3. Do not include personal paths, private URLs, API tokens, or credentials in code, tests, or fixtures.
4. Do not modify `Cargo.toml` / `package.json` versions in regular feature or bugfix PRs.
5. Ensure `cargo check --workspace --tests --locked`, `cargo test -p crossagents-api-types --lib --locked` (with up-to-date `bindings/`), `npm --prefix apps/gui run typecheck`, and `npm --prefix apps/gui test` pass before requesting review.
6. Read and abide by our [Code of Conduct](CODE_OF_CONDUCT.md).

## Release Workflow

Releases are decoupled from regular commits on `main` and are triggered by pushing a `v*` Git tag (e.g. `v0.3.77`) or running the release workflows manually via `workflow_dispatch`. Maintainers bump versions across `Cargo.toml`, `Cargo.lock`, `apps/gui/package.json`, and `apps/gui/package-lock.json` using:

```sh
node scripts/bump-version.mjs [version] --stage
```

The repository's `.githooks/` version auto-bump is disabled by default (`AUTO_BUMP=1` opts in when desired).
