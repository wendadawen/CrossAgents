# CrossAgents Mobile Host Shell

Thin mobile platform adapter for Android (`apps/android`).

- **Capabilities**: Android WebView + native bridge pairing, remote hub transport (`iroh` QUIC / direct HTTPS), safe-area insets, system back-gesture integration, and soft-keyboard viewport adaptation.
- **Boundary**: implements `PlatformHost` from `@crossagents/core` (`packages/core/src/host.ts`) and must never import from `apps/desktop` or `apps/web`.
