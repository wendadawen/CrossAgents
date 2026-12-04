import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { mkdirSync, rmSync } from "node:fs";
import { join } from "node:path";
import { openTeamPane, TEAM_PANE, TOOL_CONTROL, waitUntil } from "./harness.mjs";

const sheet = '.ca-sheet-backdrop[aria-modal="true"]';
const filter = 'input[aria-label="筛选文件夹"]';
const workspace = '.home-composer ~ * .chip-menu button[aria-haspopup="listbox"]';

async function key(page, key, code, shift = false) {
  const modifiers = shift ? 8 : 0;
  await page.send("Input.dispatchKeyEvent", { type: "rawKeyDown", key, code: key, windowsVirtualKeyCode: code, modifiers });
  await page.send("Input.dispatchKeyEvent", { type: "keyUp", key, code: key, windowsVirtualKeyCode: code, modifiers });
}

async function press(page, expression, touch) {
  const { x, y } = await page.evaluate(`(async () => {
    const el = ${expression};
    el.scrollIntoView({ block: "nearest", inline: "nearest", behavior: "instant" });
    let previous;
    for (let i = 0; i < 60; i++) {
      await new Promise(requestAnimationFrame);
      const r = el.getBoundingClientRect();
      const point = { x: r.x+r.width/2, y: r.y+r.height/2 };
      if (previous && Math.abs(previous.x-point.x) < 0.5 && Math.abs(previous.y-point.y) < 0.5 && el.contains(document.elementFromPoint(point.x, point.y))) return point;
      previous = point;
    }
    throw new Error("Overlay interaction target never became stable and hit-testable: " + el.outerHTML.slice(0, 160));
  })()`);
  if (touch) {
    await page.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x, y }] });
    await page.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  } else {
    await page.send("Input.dispatchMouseEvent", { type: "mousePressed", button: "left", clickCount: 1, x, y });
    await page.send("Input.dispatchMouseEvent", { type: "mouseReleased", button: "left", clickCount: 1, x, y });
  }
}

async function assertGeometry(page) {
  const result = await waitUntil(page, `(() => {
    const overlay = document.querySelector(${JSON.stringify(sheet)});
    const dialog = overlay.querySelector('.ca-sheet');
    const vv = visualViewport;
    const bounds = { left: vv.offsetLeft, right: vv.offsetLeft + vv.width, top: vv.offsetTop, bottom: vv.offsetTop + vv.height };
    const inside = el => { const r = el.getBoundingClientRect(); return r.width > 0 && r.height > 0 && r.left >= bounds.left-2 && r.right <= bounds.right+2 && r.top >= bounds.top-2 && r.bottom <= bounds.bottom+2; };
    return [dialog, dialog.querySelector('button[aria-label="关闭"]'), [...dialog.querySelectorAll('button')].find(b => b.textContent === '选择此目录')].every(inside);
  })()`, "sheet, header and footer fit in the visual viewport", 5_000);
  assert.equal(result, true);
}

/** Built GUI/Web bundles and live Hub directory API, with Chromium CDP input and viewport.
 * Mobile coverage uses touch emulation, IME-sized viewport changes and the app Back callback.
 * Native WebView, OS Back delivery and a real keyboard/IME require device coverage.
 */
export async function verifyOverlayContract(page, mobile, errors, workFixture) {
  const ready = (expr, label) => waitUntil(page, `Boolean(${expr})`, label, 10_000, errors);
  const opened = `document.querySelector(${JSON.stringify(sheet)})`;
  const query = `document.querySelector(${JSON.stringify(filter)})`;
  const button = `document.querySelector(${JSON.stringify(workspace)})`;
  const viewport = `({ width: innerWidth, height: innerHeight, deviceScaleFactor: devicePixelRatio,
    screenWidth: screen.width, screenHeight: screen.height, orientation: screen.orientation.type,
    angle: screen.orientation.angle, touchPoints: navigator.maxTouchPoints, coarse: matchMedia("(pointer: coarse)").matches })`;
  await ready(`!document.querySelector('[aria-modal="true"], .ca-round-menu') && history.state?.crossagentsOverlay !== location.hash`, "previous browser checks left no overlay");
  const original = await page.evaluate(`({ hash: location.hash, title: document.querySelector(".ca-chat-title")?.textContent ?? null, viewport: ${viewport} })`);
  assert.equal(original.viewport.coarse, mobile, "Browser has the expected pointer mode");
  const fixtureDir = join(workFixture.hub.home, `overlay-${randomUUID()}`);
  const setMetrics = async (width, height, landscape = false) => {
    await page.send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 1, mobile: true,
      screenWidth: landscape ? 844 : 390, screenHeight: landscape ? 390 : 844,
      screenOrientation: { type: landscape ? "landscapePrimary" : "portraitPrimary", angle: landscape ? 90 : 0 } });
    await ready(`innerWidth === ${width} && innerHeight === ${height}`, `viewport ${width}×${height}`);
  };
  async function openPicker() {
    await press(page, button, mobile);
    const browse = `[...document.querySelectorAll('[role="option"]')].find(el => /浏览.*目录/.test(el.textContent))`;
    await ready(`${browse} && getComputedStyle(${browse}).visibility === "visible"`, "workspace menu contains real directory action");
    await press(page, browse, mobile);
    await ready(`${opened} && ${query} && [...${opened}.querySelectorAll('button')].some(b => b.textContent === '选择此目录' && !b.disabled)`, "live directory picker loaded");
    await ready(`${opened}.contains(document.activeElement) && document.activeElement.tagName !== 'INPUT'`, "sheet initial focus without keyboard");
    await ready(`${opened} && !${opened}.getAnimations({subtree:true}).some(a => a.playState === 'running')`, "sheet entrance completed");
  }
  async function scrollDirectories() {
    const edit = `document.querySelector('button[aria-label="手动输入路径"]')`;
    const input = `document.querySelector('input[aria-label="输入完整目录路径"]')`;
    await press(page, edit, mobile);
    await ready(input, "manual directory path editor");
    await press(page, input, mobile);
    await page.evaluate(`${input}.select()`);
    await page.send("Input.insertText", { text: fixtureDir });
    const go = `[...${opened}.querySelectorAll('button')].find(b => b.textContent === "前往")`;
    await press(page, go, mobile);
    const list = `document.querySelector('[role="listbox"][aria-label="子目录列表"]')`;
    await ready(`${list}?.querySelectorAll('button').length === 48`, "real Hub served all 48 subdirectories");
    const { x, startY, endY } = await page.evaluate(`(() => { const r = ${list}.getBoundingClientRect(); return { x: r.x+r.width/2, startY: r.y+r.height*0.8, endY: r.y+r.height*0.2 }; })()`);
    if (mobile) {
      await page.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x, y: startY }] });
      for (let i = 1; i <= 6; i++) await page.send("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x, y: startY+(endY-startY)*i/6 }] });
      await page.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    } else await page.send("Input.dispatchMouseEvent", { type: "mouseWheel", x, y: startY, deltaX: 0, deltaY: 500 });
    await ready(`${list}.scrollTop > 0`, "directory list scrolls by real user gesture");
  }
  async function assertClosed() {
    await ready(`!${opened} && document.activeElement === ${button}`, "sheet closed and focus returned to workspace opener");
    assert.equal(await page.evaluate("location.hash"), "#/new");
    await ready("history.state?.crossagentsOverlay !== location.hash", "temporary browser entry retired");
  }
  try {
    for (let i = 0; i < 48; i++) mkdirSync(join(fixtureDir, `folder-${String(i).padStart(2, "0")}`), { recursive: true });
    if (mobile) await setMetrics(390, 844);
    await page.evaluate('location.hash = "#/new"');
    await ready('document.querySelector(".home-composer")', "new conversation");
    const settings = 'document.querySelector(".home-composer button[aria-label=会话设置]")';
    if (await page.evaluate(`${settings}.getAttribute("aria-expanded") === "false"`)) await press(page, settings, mobile);
    await ready(button, "workspace picker trigger");
    await openPicker();
    await assertGeometry(page);
    await scrollDirectories();
    const last = `[...${opened}.querySelectorAll('button')].find(b => b.textContent === '选择此目录')`;
    const first = `${opened}.querySelector('button[aria-label="关闭"]')`;
    await page.evaluate(`${last}.focus()`);
    await key(page, "Tab", 9);
    assert.equal(await page.evaluate(`document.activeElement === ${first}`), true, "Tab wraps at the last control");
    await key(page, "Tab", 9, true);
    assert.equal(await page.evaluate(`document.activeElement === ${last}`), true, "Shift+Tab wraps at the first control");
    for (let i = 0; i < 12; i++) {
      await key(page, "Tab", 9, i > 5);
      assert.equal(await page.evaluate(`${opened}.contains(document.activeElement)`), true, "Tab stays in the modal");
    }
    await page.evaluate(`${button}.focus()`);
    assert.equal(await page.evaluate(`${opened}.contains(document.activeElement)`), true, "background cannot take focus");
    await press(page, query, mobile);
    await page.send("Input.insertText", { text: "overlay-contract" });
    await ready(`${query}.value === "overlay-contract"`, "directory filter is editable");
    if (mobile) {
      await setMetrics(320, 844);
      await assertGeometry(page);
      await setMetrics(390, 460);
      await assertGeometry(page);
      await setMetrics(844, 390, true);
      await assertGeometry(page);
      await setMetrics(844, 230, true);
      await assertGeometry(page);
      await setMetrics(390, 844);
    }
    await key(page, "Escape", 27);
    await assertClosed();
    await openPicker();
    assert.equal(await page.evaluate('window.__crossagentsHandleBack()'), true);
    await assertClosed();
    await openPicker();
    await page.evaluate('history.back()');
    await assertClosed();
    await page.evaluate('window.__crossagentsHandleBack()');
    await ready('location.hash !== "#/new"', "Back without an overlay resumes business navigation");
    await page.evaluate('location.hash = "#/settings/services"');
    const proxyTab = `[...document.querySelectorAll('[role="tab"]')].find(el => el.textContent === "代理")`;
    await ready(proxyTab, "service settings proxy tab");
    await press(page, proxyTab, mobile);
    const proxy = `document.querySelector('button[aria-label="默认出口"]')`;
    await ready(`${proxy} && !${proxy}.disabled`, "live proxy chooser");
    await press(page, proxy, mobile);
    await ready(`${opened} && ${opened}.contains(document.activeElement)`, "proxy sheet receives focus");
    await ready(`!${opened}.getAnimations({subtree:true}).some(a => a.playState === 'running')`, "proxy sheet entrance completed");
    const picked = `${opened}.querySelector('[role="option"][aria-selected="true"]')`;
    await ready(picked, "current proxy choice is visible");
    await press(page, picked, mobile);
    await ready(`!${opened} && document.activeElement === ${proxy}`, "closing the persistent proxy sheet restores focus");
    await ready("history.state?.crossagentsOverlay !== location.hash", "proxy history entry retired");
    if (mobile) {
      const round = `document.querySelector('button[title="这个团队的每一轮"]')`;
      const menu = `document.querySelector('.ca-round-menu')`;
      const pane = `document.querySelector(${JSON.stringify(TEAM_PANE)})`;
      await page.evaluate(`location.hash = ${JSON.stringify(`#/work/${workFixture.work}/${workFixture.second.id}`)}`);
      await openTeamPane(page, errors);
      await ready(round, "round menu in the covering team pane");
      for (const dismiss of [() => key(page, "Escape", 27), () => page.evaluate("window.__crossagentsHandleBack()"), () => page.evaluate("history.back()")]) {
        await press(page, round, true);
        await ready(`${menu} && getComputedStyle(${menu}).visibility === "visible" && ${menu}.contains(document.activeElement)`, "nested round menu is open");
        await ready("history.state?.crossagentsOverlay === location.hash", "web Back armed");
        await dismiss();
        await ready(`!${menu} && ${pane} && document.activeElement === ${round}`, "one Back closes only the round menu and restores focus");
      }
      await press(page, round, true);
      const firstRound = `[...document.querySelectorAll('.ca-round-menu [role="option"]')].find(el => el.textContent.includes('第 1 轮'))`;
      await ready(`${firstRound} && getComputedStyle(${firstRound}).visibility === "visible"`, "first round option is visible");
      await press(page, firstRound, true);
      await ready(`location.hash.endsWith(${JSON.stringify(`/${workFixture.first.id}`)}) && ${pane}`, "round selection navigates in the same covering pane");
      await key(page, "Escape", 27);
      await ready(`document.querySelector(${JSON.stringify(TOOL_CONTROL)})?.getAttribute('aria-pressed') === 'false'`, "next Escape closes the covering team pane");
      await ready("history.state?.crossagentsOverlay !== location.hash", "covering pane history entry retired");
    }
  } finally {
    try {
      if (mobile) {
        const { width, height, deviceScaleFactor, screenWidth, screenHeight, orientation, angle } = original.viewport;
        await page.send("Emulation.setDeviceMetricsOverride", {
          width, height, deviceScaleFactor, mobile: true, screenWidth, screenHeight,
          screenOrientation: { type: orientation.replace(/-([a-z])/g, (_, char) => char.toUpperCase()), angle },
        });
      }
      await page.evaluate(`location.hash = ${JSON.stringify(original.hash)}`);
    } finally {
      rmSync(fixtureDir, { recursive: true, force: true });
    }
  }
  await ready(`location.hash === ${JSON.stringify(original.hash)} &&
    (document.querySelector(".ca-chat-title")?.textContent ?? null) === ${JSON.stringify(original.title)} &&
    history.state?.crossagentsOverlay !== location.hash`, "original conversation route restored");
  await ready(`JSON.stringify(${viewport}) === ${JSON.stringify(JSON.stringify(original.viewport))}`, "original viewport, orientation and input mode restored");
  console.log(`[PASS] Real-Hub shared overlays — ${mobile ? "narrow Chromium touch, simulated IME viewport and Back callback" : "wide Chromium mouse and keyboard"}, live directory API, focus, browser Back and route restoration`);
}
