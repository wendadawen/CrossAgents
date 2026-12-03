# Development Guide

## Prerequisites

- **Rust**: Version pinned in [`rust-toolchain.toml`](../rust-toolchain.toml) (`channel = "1.99"`, components `rustfmt` and `clippy`, Rust edition `2024`).
- **Node.js**: Node 24 (`apps/gui/package.json` uses `@types/node ^24.0.0`, ESM `"type": "module"`).
- **Optional**: Git, platform C/C++ build tools, and Tauri v2 prerequisites when building desktop or Android bundles.

Install frontend dependencies once:

```bash
cd apps/gui
npm ci
```

## Building Core Binaries and Frontends

### CLI and Hub

The `crossagents` binary in `crates/cli` serves CLI commands, `hub run` / `hub start`, `mcp`, and `runtime-host`:

```bash
cargo build -p crossagents-cli
```

### GUI Web Dev & Mock Preview

Run the browser dev server against a running local hub (Vite forwards `/v1/*` to `$CROSSAGENTS_HOME` or `~/.crossagents`):

```bash
cd apps/gui
npm run dev
```

Run the standalone mock UI preview without starting a hub:

```bash
cd apps/gui
npm run preview:mock
```

### Production Frontend, PWA, Desktop, and Android Builds

Run from the repository root after installing shared GUI dependencies:

```bash
npm --prefix apps/gui run typecheck       # Shared tsc --noEmit
npm --prefix apps/gui run build           # Browser development/E2E bundle
npm --prefix apps/web run build           # PWA bundle (apps/web/dist)
npm --prefix apps/mobile run build        # Android WebView assets (apps/mobile/dist)
npm --prefix apps/desktop run dev         # Desktop Tauri development window
npm --prefix apps/desktop run build       # Desktop frontend + locked Tauri Rust build
npm --prefix apps/desktop run bundle      # Full desktop installer bundle
```

For Web/PWA, build the shared WASM bindings first. From `crates/link-wasm`, with the matching `wasm-bindgen` CLI version in its Cargo.lock and the wasm32 target installed:

```bash
cargo build --release --target wasm32-unknown-unknown --locked
wasm-bindgen target/wasm32-unknown-unknown/release/crossagents_link_wasm.wasm \
  --target web --out-dir ../../packages/link-wasm/pkg --no-typescript
```

Android native tooling runs under `apps/mobile`, for example `npm --prefix apps/mobile run tauri -- android init`. The desktop and mobile Tauri projects live in their respective `src-tauri/` directories.

## Regenerating TypeScript Bindings

Shared API contracts in `crates/api-types` (and re-exported types from `crates/core`) derive `ts_rs::TS`. Regenerate `packages/protocol/bindings/*.ts` after modifying wire structs or enums:

```bash
TS_RS_EXPORT_DIR=packages/protocol/bindings cargo test -p crossagents-api-types
```

`apps/gui/tsconfig.json` maps `@bindings/*` to `../../packages/protocol/bindings/*`, and `apps/gui/src/lib/architectureGuards.test.ts` checks that `EventKind` variants match `packages/protocol/bindings/Event.ts`.

## Testing Strategy: Safe Local Runs vs. CI

### Rust Compile & Unit Tests

During development, prefer package-scoped checks and bounded test execution:

```bash
cargo check -p <crate>
cargo check --workspace --tests
cargo test -p <crate> --lib <test_name> -- --test-threads=2
```

### Avoiding macOS Gatekeeper / Subprocess Saturation in `mock-agent`

`crates/mock-agent` contains 14 integration test binaries (`crates/mock-agent/tests/*.rs`), each spawning `crossagents-mock-agent`, `crossagents mcp`, `runtime-host`, and `git` subprocesses.

- **Do not run `cargo test --workspace` or the full `crossagents-mock-agent` integration suite locally on macOS.** Compiling and executing dozens of fresh test binaries concurrently triggers heavy macOS Gatekeeper/XProtect scanning and subprocess contention.
- Instead, verify compilation with `cargo check -p crossagents-mock-agent --tests` and run only targeted integration tests when needed:

```bash
cargo test -p crossagents-mock-agent --test accounts -- --test-threads=2
```

- **Testability safeguards in `crates/mock-agent/tests/common/mod.rs`**:
  - Tests reuse `CARGO_BIN_EXE_crossagents-mock-agent` (`MOCK_AGENT`) and `crossagents_bin()` directly rather than copying executables or writing temporary wrapper scripts.
  - `hub_slots()` limits concurrent `TestHub` instances per test binary (defaulting to `available_parallelism() / 2` on Linux/Windows and capped at `2` on macOS) to avoid spawning too many simultaneous agent/git/MCP process trees. Set `CROSSAGENTS_TEST_HUBS` to override this limit explicitly, and `CROSSAGENTS_TEST_WAIT_SECS` (default `90`) to adjust event wait timeouts.

### Frontend Checks & Guards

From `apps/gui`:

```bash
npx tsc --noEmit
npm test
```

`npm test` runs all Node built-in `node --test` suites (including `architectureGuards.test.ts`, `repoHygieneGuards.test.ts`, `packaging.test.mjs`, and `ui-metrics.test.mjs`).

## Release & Version Tagging Flow

All workspace crates and `apps/gui` share one synchronized version (`[workspace.package].version` in `Cargo.toml`, local `crossagents-*` entries in `Cargo.lock` and `crates/link-wasm/Cargo.lock`, `apps/gui/package.json`, and `apps/gui/package-lock.json`).

1. Verify version consistency across all five files:

```bash
node scripts/bump-version.mjs --check
```

2. Bump the patch version (or specify an explicit `X.Y.Z` version):

```bash
node scripts/bump-version.mjs [--stage]
# or
node scripts/bump-version.mjs 0.4.0 [--stage]
```

3. Tagging `v<version>` (matching `apps/gui/package.json`) and pushing triggers the release workflows in `.github/workflows/`.
