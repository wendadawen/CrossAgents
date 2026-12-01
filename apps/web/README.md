# CrossAgents Web / PWA Host Shell

Thin browser & iOS/Android PWA host adapter (`vite --mode pwa`).

- **Capabilities**: WebRTC DataChannel / WASM `iroh` remote transport, Web Push notifications, and `visualViewport` soft-keyboard adaptation.
- **Boundary**: implements `PlatformHost` from `@crossagents/core` (`packages/core/src/host.ts`) and must never import from `apps/desktop` or `apps/mobile`.
