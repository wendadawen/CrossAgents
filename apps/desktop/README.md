# CrossAgents Desktop

Tauri desktop application, with its native project in `src-tauri/` and platform adapter in `src/host.ts`. Uses the shared GUI and builds installers through this application's npm entry.

- `npm run dev` opens the Tauri development window.
- `npm run build` builds the frontend and desktop binary.
- `npm run bundle` packages the desktop installer.

Install dependencies in `../gui` first. Desktop owns local hub controls, native browser and terminal windows, paths, notifications and window commands.
