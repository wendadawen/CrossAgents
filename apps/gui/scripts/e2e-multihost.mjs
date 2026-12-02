// Real interactive Headless Chrome E2E regression for CrossAgents multi-host architecture.
// Drives the real built GUI (or Vite fallback) via CDP (`cdp-browser.mjs`) against stateful
// Desktop Tauri and Android Tauri bridges — verifying actual click flows, DOM state, computed CSS,
// host isolation, rename sync, revocation cleanup, and PairingGate return.
//
// Usage:
//   node scripts/e2e-multihost.mjs [--screenshots=/tmp]

import { startFrontendServer } from "./e2e-multihost/harness.mjs";
import { runDesktopTests, runMobileTest } from "./e2e-multihost/scenarios.mjs";

const deadline = setTimeout(() => {
  console.error("E2E multihost timed out after 90s");
  process.exit(2);
}, 90_000);
deadline.unref();

let desktopSrv = null;
let androidSrv = null;
try {
  desktopSrv = await startFrontendServer("desktop");
  console.log(`Desktop E2E target: ${desktopSrv.url} (${desktopSrv.source})`);
  await runDesktopTests(desktopSrv.url);

  androidSrv = await startFrontendServer("android");
  console.log(`Mobile E2E target: ${androidSrv.url} (${androidSrv.source})`);
  await runMobileTest(androidSrv.url);

  console.log("All 6 interactive headless Chrome multi-host E2E tests PASS.");
} catch (err) {
  console.error("E2E FAILED:", err);
  process.exitCode = 1;
} finally {
  clearTimeout(deadline);
  await desktopSrv?.close();
  await androidSrv?.close();
}
