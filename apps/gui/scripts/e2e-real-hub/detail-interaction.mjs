import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { hubRequest, waitUntil } from "./harness.mjs";

const normal = "上下文已压缩";
const rawPlugin = "detail-fixture-" + "long-plugin-id-".repeat(400);
const infoText = "跟随系统时自动切换深浅色。";
const nativeText = "全局缩放界面与对话文字大小";

export async function createDetailInteractionFixture(hub, cwd) {
  const request = (method, path, body) => hubRequest(hub.port, method, path, { token: hub.token, body });
  const created = await request("POST", "/v1/agents", { name: "Detail interaction", plugin: "claude", cwd });
  assert.equal(created.status, 201, created.text);
  const { id } = created.json();

  // Use the actual Hub refusal, including its unbroken value, instead of inventing API error text.
  const rejected = await request("POST", "/v1/agents", { name: "Detail refusal", plugin: rawPlugin, cwd });
  assert.equal(rejected.status, 400, rejected.text);
  const raw = rejected.json().error.message;
  assert.ok(raw.includes(rawPlugin));

  // Persist the notice through the same event store read by the real transcript endpoint.
  const database = new DatabaseSync(join(hub.home, "state.db"));
  try {
    database.exec("PRAGMA busy_timeout=5000; BEGIN IMMEDIATE");
    const insert = database.prepare("INSERT INTO events (id, ts, schema, type, data, agent_id) VALUES (?, ?, 1, ?, ?, ?)");
    insert.run(randomUUID(), new Date(Date.now() - 1000).toISOString(), "agent.compacted", JSON.stringify({ id }), id);
    insert.run(randomUUID(), new Date().toISOString(), "agent.error", JSON.stringify({ id, message: raw }), id);
    database.exec("COMMIT");
  } finally {
    database.close();
  }
  const transcript = await request("GET", `/v1/agents/${id}/transcript`);
  assert.equal(transcript.status, 200, transcript.text);
  assert.ok(transcript.json().entries.some(entry => entry.kind === "notice" && entry.message === raw));
  return { id, raw };
}

async function key(page, key, code) {
  const params = { key, code: key === " " ? "Space" : key, windowsVirtualKeyCode: code };
  const text = key === "Enter" ? "\r" : key === " " ? " " : "";
  // Native summary activation in Chromium handles Enter on keypress (CR).
  // CDP rawKeyDown deliberately omits that character event.
  await page.send("Input.dispatchKeyEvent", text
    ? { ...params, type: "keyDown", text, unmodifiedText: text }
    : { ...params, type: "rawKeyDown" });
  await page.send("Input.dispatchKeyEvent", { ...params, type: "keyUp" });
}

async function point(page, expression) {
  return page.evaluate(`(async () => {
    const el = ${expression};
    el.scrollIntoView({ block: "center", inline: "nearest", behavior: "instant" });
    for (let i = 0; i < 30; i++) {
      await new Promise(requestAnimationFrame);
      const rect = el.getBoundingClientRect();
      const x = rect.x + rect.width / 2, y = rect.y + rect.height / 2;
      if (el.contains(document.elementFromPoint(x, y))) return { x, y };
    }
    throw Error("Detail target is not hit-testable: " + el.outerHTML.slice(0, 160));
  })()`);
}

async function press(page, expression, touch) {
  const { x, y } = await point(page, expression);
  if (touch) {
    await page.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x, y }] });
    await page.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  } else {
    await page.send("Input.dispatchMouseEvent", { type: "mousePressed", button: "left", clickCount: 1, x, y });
    await page.send("Input.dispatchMouseEvent", { type: "mouseReleased", button: "left", clickCount: 1, x, y });
  }
}

const tip = 'document.querySelector(\'[role="tooltip"]\')';
const info = `document.querySelector('[data-info-tip][data-tooltip="${infoText}"]')`;
const notice = 'document.querySelector(\'[data-notice-level="error"]\')';
const summary = `${notice}.querySelector('details > summary')`;
const rawText = `${notice}.querySelector('[data-detail-text]')`;

async function tipGeometry(page, text) {
  const result = await page.evaluate(`(() => {
    const tips = [...document.querySelectorAll('[role="tooltip"]')];
    const el = tips[0];
    if (!el || tips.length !== 1 || el.textContent !== ${JSON.stringify(text)}) return null;
    const style = getComputedStyle(el), r = el.getBoundingClientRect(), v = visualViewport;
    return {
      position: style.position, color: style.backgroundColor, className: el.className,
      bounded: r.width > 0 && r.height > 0 && r.left >= v.offsetLeft - 1 && r.top >= v.offsetTop - 1 &&
        r.right <= v.offsetLeft + v.width + 1 && r.bottom <= v.offsetTop + v.height + 1
    };
  })()`);
  assert.ok(result?.bounded && result.position === "fixed" && result.color !== "rgba(0, 0, 0, 0)", JSON.stringify(result));
  return result.className;
}

export async function verifyDetailInteraction(page, fixture, mobile, errors = []) {
  const ready = (expression, label) => waitUntil(page, `Boolean(${expression})`, label, 15_000, errors);
  const viewport = `({ width: innerWidth, height: innerHeight, visualWidth: visualViewport.width, visualHeight: visualViewport.height,
    deviceScaleFactor: devicePixelRatio, screenWidth: screen.width, screenHeight: screen.height,
    orientation: screen.orientation.type, angle: screen.orientation.angle,
    touchPoints: navigator.maxTouchPoints, coarse: matchMedia("(pointer: coarse)").matches })`;
  const original = await page.evaluate(`({ hash: location.hash, origin: location.origin,
    title: document.querySelector(".ca-chat-title")?.textContent ?? null, viewport: ${viewport} })`);
  assert.equal(original.viewport.coarse, mobile, "Real browser has the expected pointer mode");
  if (mobile) assert.ok(original.viewport.touchPoints > 0, "Narrow browser supports touch input");
  const { width, height, visualHeight, deviceScaleFactor, screenWidth, screenHeight, orientation, angle } = original.viewport;
  const metrics = (nextHeight) => page.send("Emulation.setDeviceMetricsOverride", {
    width, height: nextHeight, deviceScaleFactor, mobile: true, screenWidth, screenHeight,
    screenOrientation: { type: orientation.replace(/-([a-z])/g, (_, char) => char.toUpperCase()), angle },
  });
  const tipVisible = text => `${tip}?.textContent === ${JSON.stringify(text)} && getComputedStyle(${tip}).visibility === "visible"`;
  try {
    await page.evaluate('location.hash = "#/settings/preferences"');
    await ready(info, "preferences short explanation from the built GUI");
    if (mobile) {
      await press(page, info, true);
    } else {
      const { x, y } = await point(page, info);
      await page.send("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
    }
    await ready(tipVisible(infoText), "InfoTip visible by pointer or touch");
    const sharedStyle = await tipGeometry(page, infoText);
    if (mobile) {
      const reducedHeight = Math.min(height, 500);
      assert.ok(reducedHeight < height, "Touch browser starts at a viewport tall enough to reduce");
      await metrics(reducedHeight);
      await ready(`innerHeight === ${reducedHeight} && visualViewport.height < ${visualHeight}`, "Real visual viewport shrank");
      await ready(tipVisible(infoText), "tip remains anchored at reduced viewport");
      await tipGeometry(page, infoText);
      await metrics(height);
      await ready(`innerHeight === ${height} && visualViewport.height === ${visualHeight}`, "Original visual viewport restored");
      await press(page, info, true);
      await ready(`!${tip}`, "tapping InfoTip a second time closes it");
    } else {
      await key(page, "Escape", 27);
      await ready(`!${tip}`, "Escape closes pointer tip");
      await key(page, "Tab", 9);
      await page.evaluate(`${info}.focus()`);
      await ready(`${tipVisible(infoText)} && document.activeElement === ${info}`, "keyboard focus opens InfoTip");
      await key(page, "Escape", 27);
      await ready(`!${tip}`, "Escape closes keyboard tip");
      const ordinary = `document.querySelector('[title="${nativeText}"]')`;
      const { x, y } = await point(page, ordinary);
      await page.send("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
      await ready(tipVisible(nativeText), "ordinary title uses rendered short tip");
      assert.equal(await tipGeometry(page, nativeText), sharedStyle);
    }

    await page.evaluate(`location.hash = ${JSON.stringify("#/s/" + fixture.id)}`);
    await ready(`${notice} && document.body.innerText.includes(${JSON.stringify(normal)})`, "real persisted normal and refused notices");
    await ready(`!${tip} && !document.querySelector('[aria-modal="true"], .ca-round-menu') &&
      history.state?.crossagentsOverlay !== location.hash && !${summary}.closest('[inert]')`, "previous tip and overlay dismissed on detail route");
    assert.equal(await page.evaluate(`${notice}.querySelector('details').open`), false);
    assert.ok((await page.evaluate(`${notice}.innerText`)).includes("发生错误"));
    assert.ok(!(await page.evaluate(`${notice}.innerText`)).includes(rawPlugin));
    assert.equal(await page.evaluate('document.querySelector(\'[data-notice-level="info"] details\') === null'), true);

    if (mobile) await press(page, summary, true);
    else {
      await page.send("Page.bringToFront", {});
      await page.evaluate(`${summary}.focus()`);
      await ready(`document.hasFocus() && document.activeElement === ${summary}`, "native detail summary receives keyboard focus");
      await key(page, "Enter", 13);
    }
    await ready(`${notice}.querySelector('details').open`, "detail opens by keyboard or touch");
    if (!mobile) {
      await ready(`document.activeElement === ${summary}`, "keyboard activation retains summary focus");
      await key(page, " ", 32);
      await ready(`!${notice}.querySelector('details').open`, "Space closes the native detail");
      await key(page, " ", 32);
      await ready(`${notice}.querySelector('details').open`, "Space reopens the native detail");
    }
    const layout = await page.evaluate(`(() => {
      const el = ${rawText}, rect = el.getBoundingClientRect();
      return { text: el.textContent, scrollable: el.scrollHeight > el.clientHeight,
        bounded: el.scrollWidth <= el.clientWidth + 1 && rect.left >= -1 && rect.right <= innerWidth + 1 &&
          document.documentElement.scrollWidth <= innerWidth + 1,
        focusable: el.tabIndex === 0 };
    })()`);
    assert.equal(layout.text, fixture.raw);
    assert.ok(layout.scrollable && layout.bounded && layout.focusable, JSON.stringify({ ...layout, text: undefined }));
    if (mobile) {
      const { x, y } = await point(page, rawText);
      await page.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x, y: y + 40 }] });
      for (let i = 1; i <= 6; i++) await page.send("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x, y: y + 40 - i * 14 }] });
      await page.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    } else {
      await key(page, "Tab", 9);
      await ready(`document.activeElement === ${rawText}`, "Tab moves from summary to raw detail");
      await key(page, "PageDown", 34);
    }
    await ready(`${rawText}.scrollTop > 0`, "opened raw detail can be scrolled by real input");
    await page.send("Browser.grantPermissions", { origin: original.origin, permissions: ["clipboardReadWrite", "clipboardSanitizedWrite"] });
    await page.send("Page.bringToFront", {});
    await press(page, `${notice}.querySelector('button[title="复制详情"]')`, mobile);
    await ready(`${notice}.innerText.includes("已复制")`, "copy succeeded");
    assert.equal(await page.evaluate("navigator.clipboard.readText()"), fixture.raw);
    await press(page, summary, mobile);
    await ready(`!${notice}.querySelector('details').open`, "detail closes again");
  } finally {
    if (mobile) await metrics(height);
    await page.evaluate(`location.hash = ${JSON.stringify(original.hash)}`);
  }
  await ready(`location.hash === ${JSON.stringify(original.hash)} &&
    (document.querySelector(".ca-chat-title")?.textContent ?? null) === ${JSON.stringify(original.title)}`, "Original route restored after detail interaction");
  await ready(`JSON.stringify(${viewport}) === ${JSON.stringify(JSON.stringify(original.viewport))}`, "Original viewport and touch mode restored");
  console.log("[PASS] Real Hub detail interaction — shared short-tip style, full refused message, input scrolling and clipboard");
}
