import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { createWorkContext, verifyWorkContext } from "./work-context.mjs";
import { verifyCommitGraph } from "./commit-graph.mjs";
import { verifyWorkspaceLabel } from "./workspace-label.mjs";
import { verifyOverlayContract } from "./overlay-contract.mjs";
import { createDetailInteractionFixture, verifyDetailInteraction } from "./detail-interaction.mjs";
import { createToolEvidenceFixture, verifyToolEvidence } from "./tool-evidence.mjs";
import { verifyCommandLogChrome, verifyPdfChrome } from "./chrome-tests.mjs";
import { verifyMarkdownCodeOverflow } from "./markdown-overflow.mjs";
import { launchCdpBrowser } from "../cdp-browser.mjs";
import { hubRequest, noSandbox, startGuiProxyServer, waitUntil } from "./harness.mjs";

/** Exercise the actual PWA bundle and its direct HTTP/SSE transport with a real issued client. */
export async function verifyWebClient(hub, agent) {
  const detailFixture = await createDetailInteractionFixture(hub, agent.cwd);
  const toolFixture = await createToolEvidenceFixture(hub, agent.cwd);
  const issued = await hubRequest(hub.port, "POST", "/v1/devices", {
    token: hub.token,
    body: { name: "Web E2E", level: "admin", os: "other" },
  });
  assert.equal(issued.status, 200);
  const { device, token } = issued.json();
  const server = await startGuiProxyServer(hub.port, undefined, { web: true });
  try {
    const consoleErrors = [];
    const page = await launchCdpBrowser({ width: 390, height: 844, mobile: true, noSandbox, onConsoleError: (message) => consoleErrors.push(message) });
    try {
      await page.navigate(`${server.url}/#/`);
      const gate = '[data-testid="pairing-gate"]';
      await waitUntil(page, `!!document.querySelector('${gate}')`, "Web pairing gate rendered");
      await page.evaluate(`Array.from(document.querySelectorAll('[role="tablist"] button')).find(button => button.textContent.includes('HTTPS')).click()`);
      await page.evaluate(`(() => {
        const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
        for (const [selector, value] of [['input[placeholder="https://hub.example.com"]', ${JSON.stringify(server.url)}], ['input[placeholder="cad_..."]', ${JSON.stringify(token)}]]) {
          const input = document.querySelector(selector);
          setter.call(input, value);
          input.dispatchEvent(new Event('input', { bubbles: true }));
        }
      })()`);
      await page.evaluate(`Array.from(document.querySelectorAll('${gate} button')).find(button => button.textContent.trim() === '连接 Hub').click()`);
      await waitUntil(page, `!document.querySelector('${gate}') && !!document.querySelector('.home-composer')`, "Real client token paired through Web direct transport");
      await page.evaluate(`location.hash = ${JSON.stringify(`#/s/${agent.id}`)}`);
      await waitUntil(page, `!!document.querySelector('.pane .composer') && document.querySelector('.topbar')?.innerText.includes(${JSON.stringify(agent.topic)})`, "Web shared conversation composer rendered");
      await verifyMarkdownCodeOverflow(page, consoleErrors, true);
      await verifyCommandLogChrome(page, consoleErrors);
      await verifyPdfChrome(page, consoleErrors, readFileSync(join(agent.cwd, "large-multipage-report.pdf")));
      assert.equal(await page.evaluate("document.documentElement.scrollWidth > innerWidth"), false);
      const workContext = await createWorkContext(hub);
      await verifyWorkContext(page, workContext, agent, true, consoleErrors);
      await verifyCommitGraph(page, hub, consoleErrors);
      await verifyWorkspaceLabel(page, hub, consoleErrors);
      await verifyOverlayContract(page, true, consoleErrors, workContext);
      assert.equal(await page.evaluate("typeof window.crossagents?.writeClipboard === 'function'"), true, "Web bridge delegates to the browser clipboard");
      await verifyDetailInteraction(page, detailFixture, true, consoleErrors);
      await verifyToolEvidence(page, toolFixture, consoleErrors);
      await page.evaluate(`location.hash = '#/settings/device'`);
      await waitUntil(page, `document.body.innerText.includes('连接的客户端') && document.body.innerText.includes('共享 Hub')`, "Web connected-client list and Hub sharing rendered");
      assert.equal(await page.evaluate("document.documentElement.scrollWidth > innerWidth"), false);
      assert.deepEqual(consoleErrors, [], "Connected Web client must have no browser errors");

      const revoked = await hubRequest(hub.port, "DELETE", `/v1/devices/${encodeURIComponent(device.id)}`, { token: hub.token });
      assert.equal(revoked.status, 200);
      await waitUntil(page, `!!document.querySelector('${gate}')`, "Revoked Web client returned to pairing gate");
      const store = await page.evaluate(`JSON.parse(localStorage.getItem('crossagents.mobile.hubs.v2') || '{"hubs":[]}').hubs.length`);
      assert.equal(store, 0, "Revocation must clear the stored client token");
      console.log("[PASS] Real-Hub Web E2E — Web/PWA narrow layout, real client-token pairing, session, tool evidence, sharing, SSE revocation and cleanup");
    } finally {
      await page.close();
    }
  } finally {
    await server.close();
  }
}
