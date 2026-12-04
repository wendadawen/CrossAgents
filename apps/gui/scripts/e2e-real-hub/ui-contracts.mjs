import assert from "node:assert/strict";
import { launchCdpBrowser } from "../cdp-browser.mjs";
import { verifyComposerAtViewports } from "./composer-geometry.mjs";
import {
  activeDocumentStream,
  eventDocument,
  noSandbox,
  startGuiProxyServer,
  trackEventDocuments,
  waitForEventWire,
  waitUntil,
} from "./harness.mjs";
import { createSoloFixture } from "./http-tests.mjs";
import { createSettingRowFixture, removeSettingRowFixture, verifySettingRows } from "./setting-row.mjs";

async function withGuiPage(hub, { mobile = false } = {}, verify) {
  const proxy = await startGuiProxyServer(hub.port, hub.token);
  try {
    const errors = [];
    const page = await launchCdpBrowser({
      width: mobile ? 390 : 1280,
      height: mobile ? 844 : 800,
      mobile,
      noSandbox,
      onConsoleError: error => errors.push(error),
    });
    try {
      await trackEventDocuments(page);
      await page.send("Page.addScriptToEvaluateOnNewDocument", {
        source: `(() => {
          window.__REAL_HUB_UI_ERRORS__ = [];
          window.addEventListener("error", ev => window.__REAL_HUB_UI_ERRORS__.push(ev.message));
          window.addEventListener("unhandledrejection", ev => window.__REAL_HUB_UI_ERRORS__.push(String(ev.reason)));
        })();`,
      });
      await page.navigate(`${proxy.url}/#/new`);
      await waitUntil(page, '!!document.querySelector(".home-composer")', "Real GUI connected", 15_000, errors);
      const documentId = await eventDocument(page);
      await waitForEventWire(proxy, () => activeDocumentStream(proxy, documentId), "UI scenario connected to real Hub SSE");
      await verify(page, errors);
      assert.deepEqual(await page.evaluate("window.__REAL_HUB_UI_ERRORS__"), []);
      assert.deepEqual(errors, []);
    } finally {
      await page.close();
    }
  } finally {
    await proxy.close();
  }
}

export async function runSettingRowContract(hub) {
  const fixture = await createSettingRowFixture(hub);
  try {
    await withGuiPage(hub, {}, (page, errors) => verifySettingRows(page, hub, fixture, errors));
  } finally {
    await removeSettingRowFixture(hub, fixture);
  }
}

export async function runComposerContract(hub, mobile) {
  const agent = await createSoloFixture(hub);
  await withGuiPage(hub, { mobile }, (page, errors) => verifyComposerAtViewports(page, agent.id, mobile, errors, process.env.REAL_HUB_VISUAL_DIR));
}
