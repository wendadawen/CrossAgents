// Interactive Chrome against the stateful desktop/Android Tauri test bridges.
// Usage: node scripts/e2e-multihost.mjs [--scenario=desktop|android] [--screenshots=/tmp]
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { closeActiveCdpBrowsers, formatCdpBrowserLogs } from "./cdp-browser.mjs";
import { startFrontendServer } from "./e2e-multihost/harness.mjs";
import { runDesktopTests, runMobileTest } from "./e2e-multihost/scenarios.mjs";

const scenarios = { desktop: runDesktopTests, android: runMobileTest };
const requested = process.argv.find(arg => arg.startsWith("--scenario="))?.slice("--scenario=".length);

if (requested === undefined) {
  for (const scenario of Object.keys(scenarios)) {
    const result = spawnSync(process.execPath, [process.argv[1], ...process.argv.slice(2), `--scenario=${scenario}`], { stdio: "inherit" });
    if (result.status !== 0) {
      console.error(`[FAIL] Multi-host ${scenario}: ${result.error || result.signal || result.status}`);
      process.exitCode = 1;
    }
  }
} else {
  assert.ok(Object.hasOwn(scenarios, requested), `Unknown scenario: ${requested}`);
  let server;
  let ending = false;
  const abort = async (reason, code) => {
    if (ending) return;
    ending = true;
    console.error(`[FAIL] Multi-host ${requested}: ${reason}`, formatCdpBrowserLogs());
    try { await closeActiveCdpBrowsers(); }
    finally { process.exit(code); }
  };
  process.on("SIGINT", () => void abort("SIGINT", 130));
  process.on("SIGTERM", () => void abort("SIGTERM", 143));
  const deadline = setTimeout(() => void abort("timed out after 90s", 2), 90_000);
  deadline.unref();

  try {
    server = await startFrontendServer(requested);
    console.log(`Multi-host ${requested}: ${server.url} (${server.source})`);
    await scenarios[requested](server.url);
    await server.close();
    server = null;
    if (!ending) console.log(`[PASS] Multi-host ${requested}`);
  } catch (err) {
    console.error(`[FAIL] Multi-host ${requested}:`, err, formatCdpBrowserLogs());
    process.exitCode = 1;
  } finally {
    const results = await Promise.allSettled([closeActiveCdpBrowsers(), server?.close()]);
    const errors = results.filter(result => result.status === "rejected").map(result => result.reason);
    if (errors.length) throw new AggregateError(errors, "Multi-host scenario cleanup failed");
  }
}
