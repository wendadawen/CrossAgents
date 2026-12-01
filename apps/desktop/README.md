# CrossAgents Desktop Host Shell

Thin desktop platform adapter for Tauri (`apps/gui/src-tauri`).

- **Capabilities**: local hub lifecycle, direct HTTPS & `iroh` QUIC tunnel, native terminal/browser tabs, native file/path opening, folder picker, desktop notifications, and window/titlebar commands.
- **Boundary**: implements `PlatformHost` from `@crossagents/core` (`packages/core/src/host.ts`) and must never import from `apps/mobile` or `apps/web`.
