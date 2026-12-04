import assert from "node:assert/strict";
import { launchCdpBrowser } from "../cdp-browser.mjs";
import { assertNoLegacyCopy, noSandbox, saveShot, sleep, waitUntil } from "./harness.mjs";
import { DESKTOP_TAURI_INIT_SCRIPT } from "./mock-desktop.mjs";
import { MOBILE_TAURI_INIT_SCRIPT } from "./mock-mobile.mjs";

// The sidebar is the user-facing projection of the Hub's persisted solo/team identity.
const PRO_ROWS = {
  "agent:a-pro-1": ["#/s/a-pro-1", "优化 MacBook Pro 构建链路"],
  "team:w-pro-1": ["#/work/w-pro-1", "多端统一时间线与架构重构专项任务"],
};
const AIR_ROWS = { "agent:a-air-1": ["#/s/a-air-1", "MacBook Air 视觉稿评审"] };
const TEAM_PANE = '.frame-panel .tool-column section[aria-label="团队"]';
const TEAM_TAB = '.frame-panel [data-tab="team"] [role="tab"]';
const TOOL_CONTROL = '.topbar button.view-toggle[aria-label="工具与浏览器"]';

async function openTeamPane(page) {
  const control = `document.querySelector(${JSON.stringify(TOOL_CONTROL)})`;
  const tab = `document.querySelector(${JSON.stringify(TEAM_TAB)})`;
  await waitUntil(page, `!!${control}`, "Unified tools control rendered");
  await page.evaluate(`if (${control}?.getAttribute('aria-pressed') === 'false') ${control}.click()`);
  await waitUntil(page, `!!${tab}`, "Team tab in the tools row");
  await page.evaluate(`if (${tab}?.getAttribute('aria-selected') !== 'true') ${tab}.click()`);
  await waitUntil(page, `!!document.querySelector(${JSON.stringify(TEAM_PANE)}) && document.querySelectorAll('.topbar button.view-toggle').length === 1 && !document.querySelector('.pane .rail, .rail-drawer')`, "One team panel and one header control");
}

async function verifyConversationRows(page, expected, label) {
  const matches = `(() => {
    const rows = [...document.querySelectorAll('[data-row-key]')];
    const expected = ${JSON.stringify(expected)};
    return rows.length === Object.keys(expected).length && Object.entries(expected).every(([key, [href, title]]) => {
      const row = rows.find(row => row.dataset.rowKey === key);
      const link = row?.querySelector('a');
      return link?.getAttribute('href') === href && link.getClientRects().length > 0 && link.innerText.includes(title);
    });
  })()`;
  await waitUntil(page, matches, label);
}

async function verifyExpandedTranscript(page, messageId) {
  const turn = `[data-turn="${messageId}"]`;
  await waitUntil(page, `!!document.querySelector('${turn} table')`, "five-column table rendered");
  const table = await page.evaluate(`Array.from(document.querySelectorAll('${turn} table tr'), row => Array.from(row.cells, cell => cell.textContent))`);
  assert.deepEqual(table, [["Name", "Code", "Filter", "Value", "Result"], ["row", "a|b", "x|y", "value", "done"]]);
  await page.evaluate(`document.querySelector('${turn} .ca-proc-toggle').click()`);
  await waitUntil(page, `!!document.querySelector('${turn} button.tool')`, "command step rendered");
  await page.evaluate(`document.querySelector('${turn} button.tool').click()`);
  await waitUntil(page, `!!document.querySelector('${turn} pre.out')`, "expanded command output rendered");
  const layout = await page.evaluate(`(() => {
    const turn = document.querySelector('${turn}');
    const output = turn.querySelector('pre.out');
    const command = turn.querySelector('pre.cmd');
    const table = turn.querySelector('table');
    const bounds = turn.getBoundingClientRect();
    const contained = [command, output].every(el => el.getBoundingClientRect().right <= bounds.right + 1 && el.scrollWidth > el.clientWidth);
    return { contained, scrollable: output.scrollHeight > output.clientHeight, outputHeight: output.getBoundingClientRect().height, separates: output.getBoundingClientRect().bottom <= table.getBoundingClientRect().top, overflow: document.documentElement.scrollWidth > innerWidth };
  })()`);
  assert.equal(layout.contained, true, JSON.stringify(layout));
  assert.equal(layout.scrollable, true, JSON.stringify(layout));
  assert.ok(layout.outputHeight <= 361, JSON.stringify(layout));
  assert.equal(layout.separates, true, JSON.stringify(layout));
  assert.equal(layout.overflow, false, JSON.stringify(layout));
}

export async function runDesktopTests(desktopUrl) {
  const consoleErrors = [];
  const page = await launchCdpBrowser({
    width: 1280,
    height: 800,
    noSandbox,
    onConsoleError: (msg) => {
      consoleErrors.push(msg);
      console.error("[desktop console.error]", msg);
    },
  });

  try {
    await page.send("Page.addScriptToEvaluateOnNewDocument", { source: DESKTOP_TAURI_INIT_SCRIPT });
    await page.navigate(`${desktopUrl}/#/`);

    // -------------------------------------------------------------------------
    // Test 1 — HostRail Collapse & Expand Reversibility + Notice waitingCount===0
    // -------------------------------------------------------------------------
    await waitUntil(page, '!!document.querySelector(\'nav[aria-label="Hub 栏"]\')', "HostRail visible");
    await waitUntil(page, 'document.body.innerText.includes("优化 MacBook Pro 构建链路")', "local host conversation loaded");

    await verifyConversationRows(page, PRO_ROWS, "Local solo and team each have one correctly routed row");

    const railInit = await page.evaluate(`(() => {
      const rail = document.querySelector('nav[aria-label="Hub 栏"]');
      const rect = rail?.getBoundingClientRect();
      const waitBadges = [...(rail?.querySelectorAll('[class*="waitBadge"]') || [])].map((e) => e.textContent);
      return { visible: Boolean(rect && rect.width > 0 && rect.height > 0), waitBadges };
    })()`);
    assert.equal(railInit.visible, true, "HostRail should have non-zero bounding box");
    assert.deepEqual(railInit.waitBadges, [], "Open notice must NOT produce a phantom waiting badge on HostRail");
    await saveShot(page, "ca-e2e-01-desktop-rail.png");

    // Actually click collapse button
    await page.evaluate(`document.querySelector('button[aria-label="收起 Hub 栏"]').click()`);
    await waitUntil(page, '!document.querySelector(\'nav[aria-label="Hub 栏"]\')', "HostRail unmounted after collapse");
    await waitUntil(
      page,
      `(() => {
        const btn = document.querySelector('button[aria-label="展开 Hub 栏"]');
        if (!btn) return false;
        const r = btn.getBoundingClientRect();
        return r.width > 0 && r.height > 0;
      })()`,
      "Expand HostRail trigger visible with non-zero bounding box",
    );
    await saveShot(page, "ca-e2e-02-rail-collapsed.png");

    // Actually click expand button
    await page.evaluate(`document.querySelector('button[aria-label="展开 Hub 栏"]').click()`);
    await waitUntil(
      page,
      `(() => {
        const rail = document.querySelector('nav[aria-label="Hub 栏"]');
        if (!rail) return false;
        const r = rail.getBoundingClientRect();
        return r.width > 0 && r.height > 0;
      })()`,
      "HostRail re-expanded and visible",
    );
    console.log("[PASS] E2E Test 1 — HostRail collapse/expand reversibility & waitingCount=0 with open notice");

    // -------------------------------------------------------------------------
    // Test 2 — Bidirectional Rename Sync Across Pages
    // -------------------------------------------------------------------------
    await page.evaluate(`location.hash = "#/settings/device"`);
    await waitUntil(page, '!!document.querySelector(\'[data-role="hub"]\')', "Devices hub row rendered");
    const devicesBefore = await page.evaluate(`document.querySelector('[data-role="hub"]').innerText`);
    assert.ok(devicesBefore.includes("MacBook-Pro"), `Devices should show MacBook-Pro, got: ${devicesBefore}`);
    assert.ok(devicesBefore.includes("当前 Hub"), `Devices should show 当前 Hub chip, got: ${devicesBefore}`);
    assertNoLegacyCopy(await page.evaluate("document.body.innerText"), "#/settings/device");

    // Click 改名 on hub row, type "Studio-Alpha", submit
    await page.evaluate(`(() => {
      const row = document.querySelector('[data-role="hub"]');
      const btn = [...row.querySelectorAll('button')].find((b) => b.textContent.trim() === '改名');
      if (!btn) throw new Error('Missing 改名 button on hub row');
      btn.click();
    })()`);
    await waitUntil(page, '!!document.querySelector(\'[data-role="hub"] input\')', "Hub rename input appeared");
    await page.evaluate(`(() => {
      const input = document.querySelector('[data-role="hub"] input');
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
      setter.call(input, 'Studio-Alpha');
      input.dispatchEvent(new Event('input', { bubbles: true }));
    })()`);
    await sleep(50);
    await page.evaluate(`document.querySelector('[data-role="hub"] button[type="submit"]').click()`);
    await waitUntil(page, 'document.querySelector(\'[data-role="hub"]\')?.innerText.includes("Studio-Alpha")', "Devices hub row renamed to Studio-Alpha");

    // Navigate to #/settings/hosts -> verify BOTH HostPoolCard & HostSwitcher show "Studio-Alpha"
    await page.evaluate(`location.hash = "#/settings/hosts"`);
    await waitUntil(page, '!!document.querySelector(\'[data-section="hosts"] [data-host-id="host-pro"]\')', "HostPoolCard rendered");
    await waitUntil(
      page,
      `(() => {
        const poolRow = document.querySelector('[data-section="hosts"] [data-host-id="host-pro"]')?.innerText || '';
        const switcher = document.querySelector('button[aria-label*="切换 Hub"]')?.innerText || '';
        return poolRow.includes('Studio-Alpha') && switcher.includes('Studio-Alpha');
      })()`,
      "Both HostPoolCard and HostSwitcher synced to Studio-Alpha",
    );
    const connTexts = await page.evaluate(`({
      poolRow: document.querySelector('[data-section="hosts"] [data-host-id="host-pro"]').innerText,
      switcher: document.querySelector('button[aria-label*="切换 Hub"]').innerText,
    })`);
    assert.equal(connTexts.poolRow.includes("MacBook-Pro"), false, `Stale hostname in HostPoolCard: ${connTexts.poolRow}`);
    assert.equal(connTexts.switcher.includes("MacBook-Pro"), false, `Stale hostname in HostSwitcher: ${connTexts.switcher}`);
    await saveShot(page, "ca-e2e-03-rename-sync.png");
    console.log("[PASS] E2E Test 2 — Bidirectional rename sync (Devices -> HostPoolCard & HostSwitcher)");

    // -------------------------------------------------------------------------
    // Test 3 — Multi-Host Scope Isolation
    // -------------------------------------------------------------------------
    // Click MacBook-Air tile in HostRail
    await page.evaluate(`(() => {
      const tile = [...document.querySelectorAll('nav[aria-label="Hub 栏"] button')].find((b) => (b.getAttribute('aria-label') || '').includes('MacBook-Air'));
      if (!tile) throw new Error('Missing MacBook-Air HostRail tile');
      tile.click();
    })()`);
    await waitUntil(
      page,
      `(() => {
        const text = document.body.innerText;
        return text.includes('MacBook Air 视觉稿评审') && !text.includes('优化 MacBook Pro 构建链路');
      })()`,
      "Switched cleanly to Host B conversations with zero Host A leak",
    );
    await verifyConversationRows(page, AIR_ROWS, "Remote solo row with no local solo or team rows");
    await saveShot(page, "ca-e2e-04-host-switch.png");

    // Sharing and current Hub labels follow the selected remote Hub.
    await page.evaluate(`location.hash = "#/settings/device"`);
    await waitUntil(page, `(() => {
      const row = document.querySelector('[data-role="hub"]');
      const heading = document.querySelector('[data-section="host"] h2');
      return row?.innerText.includes("MacBook-Air") && row.innerText.includes("当前 Hub")
        && heading?.innerText.includes("共享 Hub（MacBook-Air）");
    })()`, "My Hub and sharing title follow the selected MacBook-Air");

    // Switch back to Studio-Alpha and verify restoration with zero Host B leak
    await page.evaluate(`(() => {
      const tile = [...document.querySelectorAll('nav[aria-label="Hub 栏"] button')].find((b) => (b.getAttribute('aria-label') || '').includes('Studio-Alpha'));
      if (!tile) throw new Error('Missing Studio-Alpha HostRail tile');
      tile.click();
    })()`);
    await waitUntil(
      page,
      `(() => {
        const text = document.body.innerText;
        return text.includes('优化 MacBook Pro 构建链路') && !text.includes('MacBook Air 视觉稿评审');
      })()`,
      "Switched back to Host A conversations cleanly",
    );
    await verifyConversationRows(page, PRO_ROWS, "Local solo and team rows restored with no remote row");
    console.log("[PASS] E2E Test 3 — Multi-host scope isolation across host switches");

    // -------------------------------------------------------------------------
    // Test 4 — Desktop Revocation Auto-Cleanup & Banner
    // -------------------------------------------------------------------------
    await page.evaluate(`location.hash = "#/settings/hosts"`);
    await waitUntil(page, '!!document.querySelector(\'[data-section="hosts"] [data-host-id="host-air"]\')', "MacBook-Air listed before revocation");
    await page.evaluate(`window.__E2E__.revokeRemoteHost("host-air")`);

    await waitUntil(
      page,
      `(() => {
        const airRow = document.querySelector('[data-section="hosts"] [data-host-id="host-air"]');
        const rail = document.querySelector('nav[aria-label="Hub 栏"]');
        const alert = document.querySelector('[role="alert"]');
        const txt = alert?.innerText || '';
        return !airRow && !rail && txt.includes('MacBook-Air') && txt.includes('吊销');
      })()`,
      "Revoked remote host removed from HostPoolCard & HostRail, and revocation banner shown",
    );
    await saveShot(page, "ca-e2e-05-revoked-banner.png");

    // Actually click the banner close button
    await page.evaluate(`document.querySelector('[role="alert"] button[aria-label="关闭提示"]').click()`);
    await waitUntil(
      page,
      `!document.querySelector('[role="alert"]')?.innerText?.includes('MacBook-Air')`,
      "Revocation banner dismissed after clicking close button",
    );
    console.log("[PASS] E2E Test 4 — Desktop revocation auto-cleanup, active fallback, and dismissible banner");

    // -------------------------------------------------------------------------
    // Test 5 — Zero Legacy Copy & 4 Canonical Settings Pages
    // -------------------------------------------------------------------------
    for (const [hash, readyExpr] of [
      ["#/", '!!document.querySelector(".home-composer")'],
      ["#/settings/hosts", '!!document.querySelector(\'[data-section="hosts"]\')'],
      ["#/settings/device", '!!document.querySelector(\'[data-role="hub"]\')'],
      ["#/settings/services", '!!document.querySelector(".services-page")'],
      ["#/settings/preferences", 'document.body.innerText.includes("主题") || document.body.innerText.includes("外观")'],
    ]) {
      await page.evaluate(`location.hash = ${JSON.stringify(hash)}`);
      await waitUntil(page, readyExpr, `page ${hash} ready`);
      const bodyText = await page.evaluate("document.body.innerText");
      assertNoLegacyCopy(bodyText, hash);
    }
    console.log('[PASS] E2E Test 5 — Zero legacy copy across Home and all 4 canonical Settings pages');

    // -------------------------------------------------------------------------
    // Test 5b — Startup Warning Timeline Entry, Wide Team Header Zero-Truncation, and Self-Pairing Block
    // -------------------------------------------------------------------------
    await page.evaluate(`document.querySelector('[data-row-key="agent:a-pro-1"] a').click()`);
    await waitUntil(
      page,
      'document.body.innerText.includes("MCP server startup warning: demo-server timed out")',
      "Startup driver warning rendered on session timeline",
    );
    await waitUntil(page, `document.querySelector('[data-timeline-notice="n-startup-1"][data-notice-level="warning"]')?.innerText.includes('MCP server startup warning: demo-server timed out')`, "Startup notice uses the Hub warning severity");
    await verifyExpandedTranscript(page, "rendering-regression");
    await waitUntil(page, `location.hash === '#/s/a-pro-1'
      && document.querySelector('.topbar .ca-chat-title')?.innerText === '优化 MacBook Pro 构建链路'
      && !!document.querySelector('[data-row-key="agent:a-pro-1"] [aria-current="page"]')
      && !document.querySelector(${JSON.stringify(`${TEAM_TAB}, ${TEAM_PANE}, [data-round]`)})`, "Solo conversation opens independently with no team context");

    await page.evaluate(`document.querySelector(${JSON.stringify(TOOL_CONTROL)}).click()`);
    await waitUntil(page, `!!document.querySelector('.frame-panel .tool-column') && !document.querySelector(${JSON.stringify(TEAM_TAB)})`, "Solo tools have no team label");
    await page.evaluate(`document.querySelector('.frame-panel button[aria-label="收起工具列"]').click()`);

    await page.evaluate(`document.querySelector('[data-row-key="team:w-pro-1"] a').click()`);
    await waitUntil(
      page,
      'Boolean(document.querySelector(".topbar")?.innerText?.includes("多端统一时间线与架构重构专项任务"))',
      "Wide team page rendered",
    );
    await waitUntil(page, `document.querySelector('.topbar [role="status"]')?.textContent === '卡住'`, "Hub-projected stalled round on wide team header");
    await waitUntil(page, `document.querySelector('[data-round="r-pro-1"]')?.innerText.includes('第 1 轮')`, "Authoritative round number in wide team conversation");
    const wideTeamCheck = await page.evaluate(`(() => {
      const pane = document.querySelector(".pane");
      const topbar = document.querySelector(".topbar");
      const composer = document.querySelector(".composer");
      const textarea = composer?.querySelector("textarea");
      const sendBtn = composer?.querySelector("button.send");
      const leading = textarea?.nextElementSibling;
      const trailing = sendBtn?.parentElement;
      const titleEl = [...(topbar?.querySelectorAll("h1, h2, .ca-chat-titles, .title, button, span") || [])]
        .find((el) => (el.textContent || "").includes("多端统一时间线与架构重构专项任务"));
      const paneCs = pane ? getComputedStyle(pane) : null;
      const compCs = composer ? getComputedStyle(composer) : null;
      const taCs = textarea ? getComputedStyle(textarea) : null;
      const leadingCs = leading ? getComputedStyle(leading) : null;
      const trailingCs = trailing ? getComputedStyle(trailing) : null;
      const topRect = topbar?.getBoundingClientRect();
      const firstRect = leading?.getBoundingClientRect();
      const sendRect = sendBtn?.getBoundingClientRect();
      return {
        overflow: document.documentElement.scrollWidth > window.innerWidth,
        topbarText: topbar?.innerText || "",
        topbarTop: topRect ? Math.round(topRect.top) : -1,
        topbarHeight: topRect ? Math.round(topRect.height) : 0,
        titleWidth: titleEl ? Math.round(titleEl.getBoundingClientRect().width) : 0,
        paneDisplay: paneCs?.display,
        panePos: paneCs?.position,
        composerDisplay: compCs?.display,
        composerRadius: compCs ? parseFloat(compCs.borderTopLeftRadius) : 0,
        taBorderStyle: taCs?.borderTopStyle,
        taResize: taCs?.resize,
        leadingDisplay: leadingCs?.display,
        trailingDisplay: trailingCs?.display,
        leadingWrap: leadingCs?.flexWrap,
        trailingWrap: trailingCs?.flexWrap,
        controlRowDelta: firstRect && sendRect ? Math.abs(Math.round(firstRect.top - sendRect.top)) : 999,
        sendRightOfChips: !!(firstRect && sendRect && sendRect.left > firstRect.left),
      };
    })()`);
    assert.equal(wideTeamCheck.overflow, false, "Wide team page must not overflow horizontally");
    assert.equal(
      wideTeamCheck.topbarText.includes("终止团队任务"),
      false,
      `终止团队任务 must stay inside ··· menu, not primary topbar: ${wideTeamCheck.topbarText}`,
    );
    assert.ok(wideTeamCheck.titleWidth >= 80, `Wide team topbar title crushed: width=${wideTeamCheck.titleWidth}`);
    assert.equal(wideTeamCheck.paneDisplay, "flex", `Wide team .pane lost flex layout: ${JSON.stringify(wideTeamCheck)}`);
    assert.equal(wideTeamCheck.panePos, "relative", `Wide team .pane lost position:relative: ${JSON.stringify(wideTeamCheck)}`);
    assert.ok(
      wideTeamCheck.topbarTop >= 0 && wideTeamCheck.topbarTop < 120 && wideTeamCheck.topbarHeight >= 36,
      `Wide team .topbar missing or scrolled off-screen: ${JSON.stringify(wideTeamCheck)}`,
    );
    assert.equal(wideTeamCheck.composerDisplay, "grid", `Wide team .composer lost card layout: ${JSON.stringify(wideTeamCheck)}`);
    assert.ok(wideTeamCheck.composerRadius >= 12, `Wide team .composer lost border-radius: ${JSON.stringify(wideTeamCheck)}`);
    assert.equal(wideTeamCheck.taBorderStyle, "none", `Wide team .composer textarea has native border: ${JSON.stringify(wideTeamCheck)}`);
    assert.equal(wideTeamCheck.taResize, "none", `Wide team .composer textarea has native resize handle: ${JSON.stringify(wideTeamCheck)}`);
    assert.equal(wideTeamCheck.leadingDisplay, "flex", `Wide team leading controls lost horizontal flex: ${JSON.stringify(wideTeamCheck)}`);
    assert.equal(wideTeamCheck.trailingDisplay, "flex", `Wide team trailing controls lost horizontal flex: ${JSON.stringify(wideTeamCheck)}`);
    assert.equal(wideTeamCheck.leadingWrap, "nowrap", `Wide team leading controls wrapped vertically: ${JSON.stringify(wideTeamCheck)}`);
    assert.equal(wideTeamCheck.trailingWrap, "nowrap", `Wide team trailing controls wrapped vertically: ${JSON.stringify(wideTeamCheck)}`);
    assert.ok(
      wideTeamCheck.controlRowDelta <= 16 && wideTeamCheck.sendRightOfChips,
      `Wide team composer controls collapsed onto separate rows: ${JSON.stringify(wideTeamCheck)}`,
    );
    // The unified team tool must occupy the frame's resizable right column.
    await openTeamPane(page);
    const panelGeometry = await page.evaluate(`(() => {
      const panel = document.querySelector('.frame-panel');
      const main = document.querySelector('.frame-main');
      const composer = document.querySelector('.composer');
      const rect = panel?.getBoundingClientRect();
      return {
        position: panel && getComputedStyle(panel).position,
        docked: !!(rect && main && composer && rect.left >= main.getBoundingClientRect().right - 1 && rect.left >= composer.getBoundingClientRect().right - 1),
        overflow: document.documentElement.scrollWidth > innerWidth,
        panels: document.querySelectorAll('.frame-panel .tool-column').length,
        resize: !!document.querySelector('.frame-resize-panel')
      };
    })()`);
    assert.equal(panelGeometry.position, "static");
    assert.ok(panelGeometry.docked && panelGeometry.resize && !panelGeometry.overflow, JSON.stringify(panelGeometry));
    assert.equal(panelGeometry.panels, 1);
    // Member links carry the selected round and preserve the shared panel.
    const memberLink = `${TEAM_PANE} a[href="#/s/a-pro-worker/round/r-pro-1"]`;
    await waitUntil(page, `document.querySelector(${JSON.stringify(`${memberLink} .truncate`)})?.innerText === 'Pro-Team-Worker'`, "Team member link carries the authoritative round");
    await page.evaluate(`document.querySelector(${JSON.stringify(memberLink)}).click()`);
    await waitUntil(page, `location.hash === '#/s/a-pro-worker/round/r-pro-1'
      && document.querySelector('.topbar.ca-chat-head button.title.name-button')?.innerText === 'Pro-Team-Worker'
      && document.querySelector('.topbar [role="status"]')?.textContent === '卡住'
      && !!document.querySelector('[data-row-key="team:w-pro-1"] [aria-current="page"]')`, "Team member opens its own conversation in the same round and team");
    await page.evaluate(`history.back()`);
    await waitUntil(page, `location.hash === '#/work/w-pro-1' && document.querySelector('.topbar [role="status"]')?.textContent === '卡住' && !!document.querySelector('[data-round="r-pro-1"]')`, "Returning to the team preserves its round and status");

    await page.evaluate(`location.hash = '#/s/a-lead-1/round/r-pro-1'`);
    await waitUntil(page, `location.hash === '#/s/a-lead-1/round/r-pro-1'
      && document.querySelector('.topbar [role="status"]')?.textContent === '卡住'
      && !!document.querySelector('[data-round="r-pro-1"]')
      && !!document.querySelector('[data-row-key="team:w-pro-1"] [aria-current="page"]')`, "Leader's round-specific conversation link preserves the same round history");
    await page.evaluate(`history.back()`);
    await waitUntil(page, `location.hash === '#/work/w-pro-1' && document.querySelector('.topbar [role="status"]')?.textContent === '卡住' && !!document.querySelector('[data-round="r-pro-1"]')`, "Returning from the Leader's round link preserves the team history and status");

    await page.evaluate(`location.hash = '#/s/a-lead-1'`);
    await waitUntil(page, `location.hash === '#/work/w-pro-1' && document.querySelector('.topbar [role="status"]')?.textContent === '卡住' && !!document.querySelector('[data-round="r-pro-1"]')`, "Leader's bare conversation link resolves to its canonical team with the same round history");

    // Test self-pairing rejection on #/settings/hosts using a valid ca1- invite targeting local host
    const selfCode = `ca1-${Buffer.from(
      JSON.stringify({
        e: "ab".repeat(32),
        r: "https://relay.example./",
        a: ["192.168.1.20:1"],
        s: "self-secret",
        h: "MacBook-Pro",
        x: Math.floor(Date.now() / 1000) + 1800,
      }),
    ).toString("base64url")}`;
    await page.evaluate(`location.hash = "#/settings/hosts"`);
    await waitUntil(
      page,
      `[...document.querySelectorAll('button')].some((b) => b.textContent?.includes('连接新 Hub'))`,
      "Add host pairing button visible on hosts page",
    );
    await page.evaluate(`(() => {
      const btn = [...document.querySelectorAll('button')].find((b) => b.textContent?.includes('连接新 Hub'));
      btn.click();
    })()`);
    await waitUntil(page, '!!document.querySelector(\'textarea[placeholder="ca1-…"]\')', "Pairing modal textarea visible");
    await page.evaluate(`(() => {
      const ta = document.querySelector('textarea[placeholder="ca1-…"]');
      const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value').set;
      setter.call(ta, ${JSON.stringify(selfCode)});
      ta.dispatchEvent(new Event('input', { bubbles: true }));
    })()`);
    await waitUntil(
      page,
      '!!document.querySelector(\'button[data-action="pair-code"]:not(:disabled)\')',
      "Self-pair submit button enabled after valid ca1- preview",
    );
    await page.evaluate(`document.querySelector('button[data-action="pair-code"]').click()`);
    await waitUntil(
      page,
      'document.body.innerText.includes("不能使用配对码配对当前本机")',
      "Self-pairing rejection error rendered clearly",
    );
    console.log("[PASS] E2E Test 5b — Startup warning display, wide team header zero-truncation, and self-pairing rejection");

    assert.deepEqual(consoleErrors, [], `Unexpected Desktop console errors: ${consoleErrors.join(" | ")}`);
  } finally {
    await page.close();
  }
}

export async function runMobileTest(androidUrl) {
  const page = await launchCdpBrowser({
    width: 390,
    height: 844,
    mobile: true,
    noSandbox,
    onConsoleError: (msg) => console.error("[mobile console.error]", msg),
  });

  try {
    await page.send("Page.addScriptToEvaluateOnNewDocument", { source: MOBILE_TAURI_INIT_SCRIPT });
    await page.navigate(`${androidUrl}/#/new`);

    // Wait for mobile RemoteAppShell -> App -> HomeComposer to load with model chip
    await waitUntil(page, '!!document.querySelector(".home-composer")', "Mobile HomeComposer rendered");
    await waitUntil(page, '!!document.querySelector(".chip-model button")', "Mobile model picker chip rendered");

    // Assert NO permanent PDF disclaimer below composer & no horizontal overflow
    const composerCheck = await page.evaluate(`(() => {
      const text = document.body.innerText;
      const overflow = document.documentElement.scrollWidth > window.innerWidth;
      return { text, overflow, scrollW: document.documentElement.scrollWidth, innerW: window.innerWidth };
    })()`);
    assert.equal(
      composerCheck.overflow,
      false,
      `Mobile 390px overflow: scrollWidth=${composerCheck.scrollW} > innerWidth=${composerCheck.innerW}`,
    );
    for (const pdfCopy of ["不支持 PDF", "不支持上传 PDF", "暂不支持 PDF", "仅支持图片和文本"]) {
      assert.equal(composerCheck.text.includes(pdfCopy), false, `Permanent PDF disclaimer must not appear: ${pdfCopy}`);
    }
    assertNoLegacyCopy(composerCheck.text, "mobile #/new");

    // Actually click the model picker chip and verify the popup menu is opaque & within 390px viewport
    await page.evaluate(`document.querySelector(".chip-model button").click()`);
    await waitUntil(page, '!!document.querySelector(".menu .menu-item")', "Mobile model picker menu opened");
    const menuCheck = await page.evaluate(`(() => {
      const menu = document.querySelector(".menu");
      const r = menu.getBoundingClientRect();
      const bg = getComputedStyle(menu).backgroundColor;
      const m = bg.match(/rgba?\\((\\d+),\\s*(\\d+),\\s*(\\d+)(?:,\\s*([\\d.]+))?\\)/);
      const alpha = m ? (m[4] === undefined ? 1 : Number(m[4])) : 0;
      return { bg, alpha, left: r.left, right: r.right, width: r.width, height: r.height, innerW: window.innerWidth };
    })()`);
    assert.ok(menuCheck.width > 0 && menuCheck.height > 0, "Model picker menu must be visible");
    assert.ok(
      menuCheck.left >= 0 && menuCheck.right <= menuCheck.innerW + 1,
      `Model picker menu overflowed 390px viewport: left=${menuCheck.left}, right=${menuCheck.right}`,
    );
    assert.ok(
      menuCheck.alpha >= 0.95,
      `Mobile model picker menu must be opaque (alpha >= 0.95), got ${menuCheck.bg} (alpha=${menuCheck.alpha})`,
    );
    await saveShot(page, "ca-e2e-06-mobile-picker.png");

    // Verify Narrow 390x844 Team page renders cleanly without topbar title crush or horizontal overflow
    await page.evaluate(`location.hash = "#/"`);
    await verifyConversationRows(page, PRO_ROWS, "Mobile solo and team each have one correctly routed row");
    await page.evaluate(`document.querySelector('[data-row-key="team:w-pro-1"] a').click()`);
    await waitUntil(
      page,
      'Boolean(document.querySelector(".topbar")?.innerText?.includes("多端统一时间线与架构重构专项任务"))',
      "Narrow 390px team page rendered",
    );
    await waitUntil(page, `(() => {
      const state = document.querySelector('.topbar.ca-chat-head [role="status"]');
      return state?.innerText === '卡住' && state.getClientRects().length > 0;
    })()`, "Hub-projected stalled round on narrow team header");
    await waitUntil(page, `document.querySelector('[data-round="r-pro-1"]')?.innerText.includes('第 1 轮')`, "Authoritative round number in narrow team conversation");
    await waitUntil(page, `document.querySelector(${JSON.stringify(TOOL_CONTROL)})?.getClientRects().length > 0`, "Narrow shared tool control is visible");
    await verifyExpandedTranscript(page, "rendering-team-regression");
    const narrowTeamCheck = await page.evaluate(`(() => {
      const topbar = document.querySelector(".topbar");
      const titleEl = [...(topbar?.querySelectorAll("h1, h2, .ca-chat-titles, .title, button, span") || [])]
        .find((el) => (el.textContent || "").includes("多端统一时间线与架构重构专项任务"));
      return {
        overflow: document.documentElement.scrollWidth > window.innerWidth,
        scrollW: document.documentElement.scrollWidth,
        innerW: window.innerWidth,
        topbarText: topbar?.innerText || "",
        topbarWidth: topbar ? Math.round(topbar.getBoundingClientRect().width) : 0,
        children: [...(topbar?.children || [])].map((c) => c.tagName + "." + c.className + "=" + Math.round(c.getBoundingClientRect().width)),
        titleWidth: titleEl ? Math.round(titleEl.getBoundingClientRect().width) : 0,
      };
    })()`);
    assert.equal(
      narrowTeamCheck.overflow,
      false,
      `Narrow 390px team page overflowed: scrollW=${narrowTeamCheck.scrollW} > innerW=${narrowTeamCheck.innerW}`,
    );
    assert.equal(
      narrowTeamCheck.topbarText.includes("终止团队任务"),
      false,
      `Narrow 390px topbar must not crowd primary bar with 终止团队任务: ${narrowTeamCheck.topbarText}`,
    );
    assert.ok(
      narrowTeamCheck.titleWidth >= 120,
      `Narrow 390px team title crushed: width=${narrowTeamCheck.titleWidth} (topbar=${narrowTeamCheck.topbarWidth}, children=${JSON.stringify(narrowTeamCheck.children)})`,
    );

    await openTeamPane(page);
    const phonePanel = await page.evaluate(`(() => {
      const panel = document.querySelector('.frame-panel');
      const rect = panel.getBoundingClientRect();
      return {
        position: getComputedStyle(panel).position,
        width: rect.width,
        viewport: innerWidth,
        overflow: document.documentElement.scrollWidth > innerWidth,
        tabs: [...panel.querySelectorAll('[role="tab"]')].map(tab => tab.textContent.trim())
      };
    })()`);
    assert.equal(phonePanel.position, "absolute");
    assert.ok(phonePanel.width <= phonePanel.viewport && !phonePanel.overflow, JSON.stringify(phonePanel));
    assert.ok(["团队", "文件", "提交图", "后台"].every(label => phonePanel.tabs.includes(label)));
    await page.evaluate(`document.querySelector('.frame-panel button[aria-label="收起工具列"]').click()`);
    await waitUntil(page, `!document.querySelector('.frame-panel .tool-column')`, "Narrow panel closes through the same control");

    // Trigger full revocation of all hosts -> verify clean return to PairingGate with notice & wiped store
    await page.evaluate(`window.__E2E_MOBILE__.revokeAll()`);
    await waitUntil(page, '!!document.querySelector(\'[data-testid="pairing-gate"]\')', "Mobile returned to PairingGate after full revocation");
    const gateCheck = await page.evaluate(`(() => {
      const gate = document.querySelector('[data-testid="pairing-gate"]');
      const alert = gate?.querySelector('[role="alert"]')?.innerText || "";
      const storeRaw = localStorage.getItem("crossagents.mobile.hubs.v2");
      const store = storeRaw ? JSON.parse(storeRaw) : null;
      return { alert, hubsCount: store?.hubs?.length ?? -1, bodyText: document.body.innerText };
    })()`);
    assert.ok(
      gateCheck.alert.includes("MacBook-Pro") && gateCheck.alert.includes("吊销"),
      `PairingGate must show revocation alert for MacBook-Pro, got: ${gateCheck.alert}`,
    );
    assert.equal(gateCheck.hubsCount, 0, `Revoked host must be wiped from storage, got count=${gateCheck.hubsCount}`);
    assert.equal(gateCheck.bodyText.includes("这台设备的名字"), false, "PairingGate must not show device-name input");
    assertNoLegacyCopy(gateCheck.bodyText, "mobile PairingGate");
    await saveShot(page, "ca-e2e-07-mobile-pairing-gate.png");

    console.log("[PASS] E2E Test 6 — Mobile 390x844 opaque model picker, clean composer, and full revocation -> PairingGate");
  } finally {
    await page.close();
  }
}
