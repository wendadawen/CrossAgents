// Real Hub scenarios run in separate processes with fresh SQLite, identities and browser profiles.
// Usage: npm --prefix apps/gui run test:e2e:real-hub [-- --scenario=wide]
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { verifyMobileResume } from "./e2e-multihost/mobile-resume.test.mjs";
import { closeActiveCdpBrowsers, formatCdpBrowserLogs } from "./cdp-browser.mjs";
import { runWideChromeDom, runNarrowChromeDom, verifyApiVersionMismatchRecovery } from "./e2e-real-hub/chrome-tests.mjs";
import { ensureBuiltBundle, hubRequest, resolveHubBinary, startGuiProxyServer, startRealHub } from "./e2e-real-hub/harness.mjs";
import { createSoloFixture, createCommandLogFixture, seedPdfFixture, runTest1RealSqliteAndRoutes, runTest2LiveSseRevocation, verifyCommandLogPersistence, verifyPdfMedia } from "./e2e-real-hub/http-tests.mjs";
import { seedMarkdownOverflow } from "./e2e-real-hub/markdown-overflow.mjs";
import { verifyWebClient } from "./e2e-real-hub/web-tests.mjs";
import { verifyNotificationIdentity } from "./e2e-real-hub/notification-identity.mjs";
import { runComposerContract, runSettingRowContract } from "./e2e-real-hub/ui-contracts.mjs";
import { runVerificationOutcome } from "./e2e-real-hub/verification-outcome.mjs";
import { runQueueLifecycle } from "./e2e-real-hub/queue-lifecycle.mjs";
import { runApprovalEvidence } from "./e2e-real-hub/approval-evidence.mjs";

async function browserFixture(hub) {
  const agent = await createSoloFixture(hub);
  const command = createCommandLogFixture(hub, agent);
  command.begin();
  command.finish();
  seedPdfFixture(hub, agent);
  return agent;
}

const scenarios = {
  "http-routes": { run: runTest1RealSqliteAndRoutes },
  "command-log": { run: async hub => verifyCommandLogPersistence(hub, await createSoloFixture(hub)) },
  "pdf": { run: async hub => verifyPdfMedia(hub, await createSoloFixture(hub)) },
  "sse-revocation": { run: runTest2LiveSseRevocation },
  wide: { bundle: "gui", run: async hub => {
    const info = await hubRequest(hub.port, "GET", "/v1/info", { token: hub.token });
    assert.equal(info.status, 200);
    await runWideChromeDom(hub, info.json(), await browserFixture(hub));
  } },
  narrow: { bundle: "gui", run: async hub => runNarrowChromeDom(hub, await browserFixture(hub)) },
  web: { bundle: "web", run: async hub => {
    const agent = await browserFixture(hub);
    seedMarkdownOverflow(hub, agent);
    await verifyWebClient(hub, agent);
  } },
  mismatch: { bundle: "gui", run: async hub => {
    const proxy = await startGuiProxyServer(hub.port, hub.token, { overrideApiVersion: "v999" });
    try { await verifyApiVersionMismatchRecovery(proxy.url); }
    finally { await proxy.close(); }
  } },
  "mobile-resume": { run: verifyMobileResume },
  "setting-row": { bundle: "gui", run: runSettingRowContract },
  "notification-identity": { bundle: "gui", run: async hub => {
    const proxy = await startGuiProxyServer(hub.port, hub.token);
    try { await verifyNotificationIdentity(hub, proxy); }
    finally { await proxy.close(); }
  } },
  "composer-desktop": { bundle: "gui", run: hub => runComposerContract(hub, false) },
  "composer-mobile": { bundle: "gui", run: hub => runComposerContract(hub, true) },
  "verification-outcome": { bundle: "gui", runWithBinary: (binPath, startHub) => runVerificationOutcome(binPath, startHub) },
  "queue-desktop": { bundle: "gui", runWithBinary: (binPath, startHub) => runQueueLifecycle(binPath, { width: 1280, web: false, startHub }) },
  "queue-narrow": { bundle: "gui", runWithBinary: (binPath, startHub) => runQueueLifecycle(binPath, { width: 390, web: false, startHub }) },
  "queue-web": { bundle: "web", runWithBinary: (binPath, startHub) => runQueueLifecycle(binPath, { width: 390, web: true, startHub }) },
  "approval-desktop": { bundle: "gui", runWithBinary: (binPath, startHub) => runApprovalEvidence(binPath, startHub) },
  "approval-narrow": { bundle: "gui", runWithBinary: (binPath, startHub) => runApprovalEvidence(binPath, startHub, { width: 390 }) },
  "approval-web": { bundle: "web", runWithBinary: (binPath, startHub) => runApprovalEvidence(binPath, startHub, { width: 390, web: true }) },
};

const requested = process.argv.find(arg => arg.startsWith("--scenario="))?.slice("--scenario=".length);
if (requested === undefined) {
  for (const scenario of Object.keys(scenarios)) {
    const result = spawnSync(process.execPath, [process.argv[1], `--scenario=${scenario}`], { stdio: "inherit" });
    if (result.status !== 0) {
      console.error(`[FAIL] Real-Hub ${scenario}: ${result.error || result.signal || result.status}`);
      process.exitCode = 1;
    }
  }
} else {
  assert.ok(Object.hasOwn(scenarios, requested), `Unknown scenario: ${requested}`);
  const scenario = scenarios[requested];
  let hub;
  let startingHub;
  let ending = false;
  let cleanupPromise;
  const cleanup = () => cleanupPromise ??= (async () => {
    await startingHub?.catch(() => {});
    const results = await Promise.allSettled([closeActiveCdpBrowsers(), hub?.stop()]);
    const errors = results.filter(result => result.status === "rejected").map(result => result.reason);
    if (errors.length) throw new AggregateError(errors, "Real-Hub scenario cleanup failed");
  })();
  const abort = async (reason, code) => {
    if (ending) return;
    ending = true;
    console.error(`[FAIL] Real-Hub ${requested}: ${reason}`);
    if (hub) console.error(hub.formatLogs());
    console.error(formatCdpBrowserLogs());
    try { await cleanup(); }
    finally { process.exit(code); }
  };
  process.on("SIGINT", () => void abort("SIGINT", 130));
  process.on("SIGTERM", () => void abort("SIGTERM", 143));
  const deadline = setTimeout(() => void abort("timed out after 90s", 2), 90_000);
  deadline.unref();
  const startHub = (binPath, options) => {
    startingHub = startRealHub(binPath, options).then(started => {
      hub = started;
      if (ending) throw new Error(`Real-Hub ${requested} is ending`);
      console.log(`Real-Hub ${requested} at 127.0.0.1:${hub.port} (pid=${hub.pid})`);
      return hub;
    });
    return startingHub;
  };
  try {
    if (scenario.bundle) ensureBuiltBundle(scenario.bundle);
    const binPath = resolveHubBinary();
    if (scenario.runWithBinary) {
      await scenario.runWithBinary(binPath, startHub);
    } else {
      await startHub(binPath);
      await scenario.run(hub);
    }
    await cleanup();
    if (!ending) console.log(`[PASS] Real-Hub ${requested}`);
  } catch (err) {
    console.error(`[FAIL] Real-Hub ${requested}:`, err);
    if (hub) console.error(hub.formatLogs());
    console.error(formatCdpBrowserLogs());
    process.exitCode = 1;
  } finally {
    await cleanup();
  }
}
