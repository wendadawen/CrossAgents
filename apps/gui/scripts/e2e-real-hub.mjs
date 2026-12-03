// Real-Hub E2E regression for CrossAgents:
// Spawns a REAL compiled `crossagents` Hub server binary (real SQLite + real HTTP + real SSE)
// in an isolated temp CROSSAGENTS_HOME and drives BOTH direct HTTP/SSE contract checks AND
// real Headless Chrome (CDP) against built `apps/gui/dist` and `apps/web/dist` — ZERO mocked Hub replies.
//
// Build both frontend bundles and the Web WASM package first. Usage:
//   CROSSAGENTS_BIN=./target/debug/crossagents npm --prefix apps/gui run test:e2e:real-hub
//   E2E_AUTO_BUILD=1 npm --prefix apps/gui run test:e2e:real-hub

import { verifyMobileResume } from "./e2e-multihost/mobile-resume.test.mjs";
import { runTest3RealChromeDom, verifyApiVersionMismatchRecovery } from "./e2e-real-hub/chrome-tests.mjs";
import {
  ensureBuiltGui,
  resolveHubBinary,
  startGuiProxyServer,
  startRealHub,
} from "./e2e-real-hub/harness.mjs";
import { runTest1RealSqliteAndRoutes, runTest2LiveSseRevocation } from "./e2e-real-hub/http-tests.mjs";
import { verifyWebClient } from "./e2e-real-hub/web-tests.mjs";

let activeHub = null;
let cleaningUp = false;

async function handleSignal(signal) {
  if (cleaningUp) return;
  cleaningUp = true;
  console.error(`Received ${signal}; stopping real Hub...`);
  await activeHub?.stop().catch(() => {});
  process.exit(128 + (signal === "SIGINT" ? 2 : 15));
}

process.on("SIGINT", () => void handleSignal("SIGINT"));
process.on("SIGTERM", () => void handleSignal("SIGTERM"));

const deadline = setTimeout(() => {
  console.error("Real-Hub E2E timed out after 90s");
  void activeHub?.stop().finally(() => process.exit(2));
}, 90_000);
deadline.unref();

try {
  ensureBuiltGui();
  const binPath = resolveHubBinary();
  console.log(`Real-Hub binary: ${binPath}`);
  activeHub = await startRealHub(binPath);
  console.log(`Real-Hub started: http://127.0.0.1:${activeHub.port} (pid=${activeHub.pid})`);

  const { info: initialInfo, agent } = await runTest1RealSqliteAndRoutes(activeHub);
  await runTest2LiveSseRevocation(activeHub);
  await runTest3RealChromeDom(activeHub, initialInfo, agent);
  await verifyWebClient(activeHub, agent);
  const mismatchSrv = await startGuiProxyServer(activeHub.port, activeHub.token, { overrideApiVersion: "v999" });
  try {
    await verifyApiVersionMismatchRecovery(mismatchSrv.url);
  } finally {
    await mismatchSrv.close();
  }

  await verifyMobileResume(activeHub);
  console.log("[PASS] Mobile lifecycle — short/long background, dropped network, event replay and unknown POST outcome");
  console.log("All 7 Real-Hub E2E tests PASS (real crossagents binary + SQLite + HTTP + SSE + Wide & Mobile Chrome + Web/PWA + Mismatch Recovery).");
} catch (err) {
  console.error("REAL-HUB E2E FAILED:", err);
  if (activeHub) {
    console.error(activeHub.formatLogs());
  }
  process.exitCode = 1;
} finally {
  clearTimeout(deadline);
  if (activeHub) {
    await activeHub.stop();
    activeHub = null;
  }
}
