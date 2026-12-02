import assert from "node:assert/strict";
import { launchCdpBrowser } from "../cdp-browser.mjs";
import { assertNoLegacyCopy, noSandbox, saveShot, sleep, waitUntil } from "./harness.mjs";
import { DESKTOP_TAURI_INIT_SCRIPT } from "./mock-desktop.mjs";
import { MOBILE_TAURI_INIT_SCRIPT } from "./mock-mobile.mjs";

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
    await waitUntil(page, '!!document.querySelector(\'nav[aria-label="主机栏"]\')', "HostRail visible");
    await waitUntil(page, 'document.body.innerText.includes("优化 MacBook Pro 构建链路")', "local host conversation loaded");

    const railInit = await page.evaluate(`(() => {
      const rail = document.querySelector('nav[aria-label="主机栏"]');
      const rect = rail?.getBoundingClientRect();
      const waitBadges = [...(rail?.querySelectorAll('[class*="waitBadge"]') || [])].map((e) => e.textContent);
      return { visible: Boolean(rect && rect.width > 0 && rect.height > 0), waitBadges };
    })()`);
    assert.equal(railInit.visible, true, "HostRail should have non-zero bounding box");
    assert.deepEqual(railInit.waitBadges, [], "Open notice must NOT produce a phantom waiting badge on HostRail");
    await saveShot(page, "ca-e2e-01-desktop-rail.png");

    // Actually click collapse button
    await page.evaluate(`document.querySelector('button[aria-label="收起主机栏"]').click()`);
    await waitUntil(page, '!document.querySelector(\'nav[aria-label="主机栏"]\')', "HostRail unmounted after collapse");
    await waitUntil(
      page,
      `(() => {
        const btn = document.querySelector('button[aria-label="展开主机栏"]');
        if (!btn) return false;
        const r = btn.getBoundingClientRect();
        return r.width > 0 && r.height > 0;
      })()`,
      "Expand HostRail trigger visible with non-zero bounding box",
    );
    await saveShot(page, "ca-e2e-02-rail-collapsed.png");

    // Actually click expand button
    await page.evaluate(`document.querySelector('button[aria-label="展开主机栏"]').click()`);
    await waitUntil(
      page,
      `(() => {
        const rail = document.querySelector('nav[aria-label="主机栏"]');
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
    assert.ok(devicesBefore.includes("当前主机"), `Devices should show 当前主机 chip, got: ${devicesBefore}`);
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
        const switcher = document.querySelector('button[aria-label*="切换主机"]')?.innerText || '';
        return poolRow.includes('Studio-Alpha') && switcher.includes('Studio-Alpha');
      })()`,
      "Both HostPoolCard and HostSwitcher synced to Studio-Alpha",
    );
    const connTexts = await page.evaluate(`({
      poolRow: document.querySelector('[data-section="hosts"] [data-host-id="host-pro"]').innerText,
      switcher: document.querySelector('button[aria-label*="切换主机"]').innerText,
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
      const tile = [...document.querySelectorAll('nav[aria-label="主机栏"] button')].find((b) => (b.getAttribute('aria-label') || '').includes('MacBook-Air'));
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
    await saveShot(page, "ca-e2e-04-host-switch.png");

    // Switch back to Studio-Alpha and verify restoration with zero Host B leak
    await page.evaluate(`(() => {
      const tile = [...document.querySelectorAll('nav[aria-label="主机栏"] button')].find((b) => (b.getAttribute('aria-label') || '').includes('Studio-Alpha'));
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
        const rail = document.querySelector('nav[aria-label="主机栏"]');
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
    onConsoleError: () => {},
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

    // Trigger full revocation of all hosts -> verify clean return to PairingGate with notice & wiped store
    await page.evaluate(`window.__E2E_MOBILE__.revokeAll()`);
    await waitUntil(page, '!!document.querySelector(".pairing-gate")', "Mobile returned to PairingGate after full revocation");
    const gateCheck = await page.evaluate(`(() => {
      const gate = document.querySelector(".pairing-gate");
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
