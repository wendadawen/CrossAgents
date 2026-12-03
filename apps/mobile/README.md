# CrossAgents Mobile

Android Tauri application, with its native project in `src-tauri/`, Kotlin extensions in `android-src/` and platform adapter in `src/host.ts`.

- `npm run build` builds the shared GUI as Android WebView assets in `dist/`.
- `npm run tauri -- android init` generates the Android project.
- `node scripts/patch-android-manifest.mjs` applies the tracked native patches.
- `npm run tauri -- android build --apk --target aarch64` builds the APK.

Install dependencies in `../gui` first. The Android native transport uses the shared Rust protocol in `crates/link-wasm`.
