# CrossAgents Web / PWA

Browser and PWA host, with its platform adapter in `src/host.ts`. The application builds the shared GUI and loads the shared generated WASM bindings from `packages/link-wasm/pkg`.

- `npm run dev` starts Vite in PWA mode.
- `npm run build` writes the PWA bundle and split WASM assets to `dist/`.

Install dependencies in `../gui` and generate the WASM bindings as described in the [development guide](../../docs/DEVELOPMENT.md).
