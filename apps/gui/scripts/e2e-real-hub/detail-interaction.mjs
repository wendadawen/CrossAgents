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
    let previous, last;
    for (let i = 0; i < 60; i++) {
      await new Promise(requestAnimationFrame);
      const rect = el.getBoundingClientRect();
      const x = rect.x + rect.width / 2, y = rect.y + rect.height / 2;
      const hit = document.elementFromPoint(x, y);
      last = { x, y, connected: el.isConnected, hit: hit?.outerHTML.slice(0, 250), rect: rect.toJSON() };
      if (previous && Math.abs(previous.x - x) < 0.5 && Math.abs(previous.y - y) < 0.5 && el.contains(hit)) return { x, y };
      previous = { x, y };
    }
    throw Error("Detail target is not stable and hit-testable: " + el.outerHTML.slice(0, 160) + " " + JSON.stringify(last));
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
const copyButton = `${rawText}.parentElement.querySelector('button')`;

async function routeState(page) {
  return page.evaluate(`(() => {
    const describe = el => el && { tag: el.tagName, className: el.getAttribute('class'),
      title: el.getAttribute('title'), stashedTitle: el.getAttribute('data-tip'), expanded: el.getAttribute('aria-expanded') };
    const previous = window.__detailPreviousAnchor;
    const point = window.__detailHoverPoint;
    return { hash: location.hash, historyState: history.state, previousAnchor: previous && {
      ...describe(previous), connected: previous.isConnected },
      pointerHit: point && describe(document.elementFromPoint(point.x, point.y)),
      stashedTitles: [...document.querySelectorAll('[data-tip]')].map(describe),
      tips: [...document.querySelectorAll('[role="tooltip"]')].map(el => ({ text: el.textContent, ...describe(el) })),
      overlays: [...document.querySelectorAll('[aria-modal="true"], .ca-round-menu')].map(describe),
      inert: [...document.querySelectorAll('[inert]')].map(describe),
      summaryInert: describe(${notice}?.querySelector('details > summary')?.closest('[inert]')),
      focus: describe(document.activeElement) };
  })()`);
}

async function swipeRawDetail(page, ready) {
  const { x, y } = await point(page, rawText);
  await page.evaluate(`(() => {
    const raw = ${rawText};
    const cleanup = new AbortController();
    const probe = window.__detailSwipe = { cleanup, start: null, released: false, ended: null, before: raw.scrollTop };
    const options = { capture: true, passive: true, signal: cleanup.signal };
    document.addEventListener('touchstart', event => {
      probe.start = { trusted: event.isTrusted, hit: raw.contains(event.target),
        target: event.target.outerHTML.slice(0, 160), y: event.touches[0].clientY };
    }, { ...options, once: true });
    raw.addEventListener('touchend', event => { probe.released = event.isTrusted; }, options);
    raw.addEventListener('scrollend', event => {
      if (event.target === raw && event.isTrusted && probe.released && raw.scrollTop > probe.before) probe.ended = raw.scrollTop;
    }, options);
  })()`);
  try {
    await page.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x, y: y + 40 }] });
    try {
      for (let i = 1; i <= 6; i++) {
        await new Promise(resolve => setTimeout(resolve, 25));
        await page.send("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x, y: y + 40 - i * 14 }] });
      }
      await new Promise(resolve => setTimeout(resolve, 80));
    } finally {
      await page.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    }
    const start = await page.evaluate("window.__detailSwipe.start");
    assert.ok(start?.trusted && start.hit, `Raw detail must receive the trusted swipe: ${JSON.stringify(start)}`);
    await ready(`${rawText}.scrollTop > 0`, "opened raw detail can be scrolled by real input");
    // touchEnd acknowledges release, not the end of Chromium's momentum scroll. A tap
    // during that sequence can stop scrolling without activating the copy control.
    await ready(`window.__detailSwipe.ended !== null && window.__detailSwipe.ended === ${rawText}.scrollTop`, "raw detail native swipe completed");
  } catch (error) {
    const state = await page.evaluate(`({ ...window.__detailSwipe, cleanup: undefined, top: ${rawText}.scrollTop })`);
    throw new Error(`${error.message}\nRaw swipe: ${JSON.stringify(state)}`, { cause: error });
  } finally {
    await page.evaluate("window.__detailSwipe.cleanup.abort(); delete window.__detailSwipe");
  }
}

async function verifyCopy(page, fixture, origin, mobile, ready) {
  await page.send("Browser.grantPermissions", { origin, permissions: ["clipboardReadWrite", "clipboardSanitizedWrite"] });
  await page.send("Page.bringToFront", {});
  await ready("document.hasFocus()", "copy targets the foreground Chromium document");
  const permissions = await page.evaluate(`(async () => ({ secure: isSecureContext,
    read: (await navigator.permissions.query({ name: 'clipboard-read' })).state,
    write: (await navigator.permissions.query({ name: 'clipboard-write' })).state,
    browserClipboard: !!navigator.clipboard, bridgeClipboard: typeof window.crossagents?.writeClipboard === 'function' }))()`);
  assert.ok(permissions.secure && permissions.browserClipboard &&
    permissions.read === "granted" && permissions.write === "granted", `Real Chromium clipboard permissions: ${JSON.stringify(permissions)}`);

  await page.evaluate(`(() => {
    const button = ${copyButton};
    const cleanup = new AbortController();
    const clipboard = navigator.clipboard;
    const nativeWrite = clipboard.writeText;
    const probe = window.__detailCopy = { cleanup, button, events: [], writes: [], statuses: [] };
    const options = { capture: true, passive: true, signal: cleanup.signal };
    for (const type of ['pointerdown', 'pointerup', 'pointercancel', 'touchstart', 'touchend', 'touchcancel', 'click']) {
      document.addEventListener(type, event => {
        probe.events.push({ type, trusted: event.isTrusted, hit: button.contains(event.target),
          target: event.target.outerHTML?.slice(0, 160), pointerType: event.pointerType,
          focused: document.hasFocus(), active: navigator.userActivation.isActive });
      }, options);
    }
    const observer = new MutationObserver(() => {
      const label = button.querySelector('[role="status"]')?.textContent;
      if (label && button.innerText.includes(label) && ${notice}.innerText.includes(label) && probe.statuses.at(-1) !== label) probe.statuses.push(label);
    });
    observer.observe(button, { childList: true, characterData: true, subtree: true });
    // Observe the real clipboard operation and return its original promise. No stubbed
    // result, alternate clipboard, or synthetic activation is involved.
    clipboard.writeText = function(text) {
      const write = { bytes: new TextEncoder().encode(text).length, exact: text === ${JSON.stringify(fixture.raw)},
        focused: document.hasFocus(), active: navigator.userActivation.isActive };
      probe.writes.push(write);
      const result = Reflect.apply(nativeWrite, this, [text]);
      result.then(() => { write.result = 'fulfilled'; }, err => { write.result = 'rejected'; write.error = { name: err.name, message: err.message }; });
      return result;
    };
    probe.restore = () => { cleanup.abort(); observer.disconnect(); delete clipboard.writeText; };
  })()`);
  try {
    assert.equal(await page.evaluate(`${copyButton}.title`), "复制详情");
    await press(page, copyButton, mobile);
    await ready(`window.__detailCopy.statuses.includes('已复制') || window.__detailCopy.statuses.includes('复制失败')`, "copy succeeded or reported clipboard failure");
    const copy = await page.evaluate(`(() => { const { events, writes, statuses } = window.__detailCopy; return { events, writes, statuses }; })()`);
    assert.ok(copy.events.some(event => event.type === "pointerdown" && event.pointerType === (mobile ? "touch" : "mouse") && event.trusted && event.hit), `CopyButton must receive the expected trusted pointer: ${JSON.stringify(copy.events)}`);
    assert.ok(copy.events.some(event => event.type === "click" && event.trusted && event.hit), `CopyButton must receive a trusted click: ${JSON.stringify(copy.events)}`);
    assert.deepEqual(copy.writes.map(({ exact, result }) => ({ exact, result })), [{ exact: true, result: "fulfilled" }], `Native clipboard write: ${JSON.stringify(copy.writes)}`);
    assert.ok(copy.statuses.includes("已复制"), `CopyButton must report success: ${JSON.stringify(copy.statuses)}`);
    assert.equal(await page.evaluate("navigator.clipboard.readText()"), fixture.raw);
    console.log(`[Real-Hub detail clipboard] trusted ${mobile ? "touch" : "mouse"} click, native write and read verified (${copy.writes[0].bytes} bytes)`);
  } catch (error) {
    const state = await page.evaluate(`(() => { const { button, events, writes, statuses } = window.__detailCopy;
      return { connected: button.isConnected, rect: button.getBoundingClientRect().toJSON(),
        label: button.innerText, title: button.title, events, writes, statuses, focused: document.hasFocus() };
    })()`);
    throw new Error(`${error.message}\nCopy permissions: ${JSON.stringify(permissions)}\nCopy state: ${JSON.stringify(state)}`, { cause: error });
  } finally {
    await page.evaluate("window.__detailCopy.restore(); delete window.__detailCopy");
  }
}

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
      await page.evaluate(`void (window.__detailPreviousAnchor = ${info})`);
      await press(page, info, true);
      await ready(tipVisible(infoText), "tap tip opens again before navigating");
    } else {
      await key(page, "Escape", 27);
      await ready(`!${tip}`, "Escape closes pointer tip");
      await key(page, "Tab", 9);
      await page.evaluate(`${info}.focus()`);
      await ready(`${tipVisible(infoText)} && document.activeElement === ${info}`, "keyboard focus opens InfoTip");
      await key(page, "Escape", 27);
      await ready(`!${tip}`, "Escape closes keyboard tip");
      const ordinary = `document.querySelector('[title="${nativeText}"]')`;
      await page.evaluate(`void (window.__detailPreviousAnchor = ${ordinary})`);
      const { x, y } = await point(page, ordinary);
      await page.evaluate(`window.__detailHoverPoint = ${JSON.stringify({ x, y })}`);
      await page.send("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
      await ready(tipVisible(nativeText), "ordinary title uses rendered short tip");
      assert.equal(await tipGeometry(page, nativeText), sharedStyle);
    }

    const beforeRoute = await routeState(page);
    await page.evaluate(`window.__detailRouteAt = performance.now(); location.hash = ${JSON.stringify("#/s/" + fixture.id)}`);
    await ready(`${notice} && document.body.innerText.includes(${JSON.stringify(normal)})`, "real persisted normal and refused notices");
    try {
      // Wait past the ordinary title's 400ms hover delay to also catch re-opening
      // under the stationary cursor. A newly focused conversation input can have its own tip.
      const currentTip = `(() => {
        const tips = [...document.querySelectorAll('[role="tooltip"]')];
        if (!tips.length) return true;
        const active = document.activeElement;
        return ${!mobile} && tips.length === 1 && active.matches(':focus-visible') &&
          active.getAttribute('aria-describedby')?.split(/\\s+/).includes(tips[0].id) &&
          tips[0].textContent === (active.getAttribute('data-tooltip') ?? active.getAttribute('title')) &&
          tips[0].textContent !== ${JSON.stringify(nativeText)} && tips[0].textContent !== ${JSON.stringify(infoText)};
      })()`;
      await ready(`performance.now() - window.__detailRouteAt >= 550 && ${currentTip} && !document.querySelector('[aria-modal="true"], .ca-round-menu') &&
        history.state?.crossagentsOverlay !== location.hash && !${summary}.closest('[inert]')`, "previous tip and overlay dismissed on detail route");
      const state = await routeState(page);
      assert.equal(state.previousAnchor.connected, false, JSON.stringify(state));
      assert.equal(state.previousAnchor.stashedTitle, null, JSON.stringify(state));
      if (!mobile) assert.equal(state.previousAnchor.title, nativeText, JSON.stringify(state));
      else assert.equal(state.previousAnchor.expanded, "false", JSON.stringify(state));
    } catch (error) {
      throw new Error(`${error.message}\nPrevious route state: ${JSON.stringify(beforeRoute)}\nDetail route state: ${JSON.stringify(await routeState(page))}`, { cause: error });
    }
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
    if (mobile) await swipeRawDetail(page, ready);
    else {
      await key(page, "Tab", 9);
      await ready(`document.activeElement === ${rawText}`, "Tab moves from summary to raw detail");
      await key(page, "PageDown", 34);
      await ready(`${rawText}.scrollTop > 0`, "opened raw detail can be scrolled by real input");
    }
    await verifyCopy(page, fixture, original.origin, mobile, ready);
    await press(page, summary, mobile);
    await ready(`!${notice}.querySelector('details').open`, "detail closes again");
  } finally {
    await page.evaluate("delete window.__detailPreviousAnchor; delete window.__detailHoverPoint; delete window.__detailRouteAt");
    if (mobile) await metrics(height);
    await page.evaluate(`location.hash = ${JSON.stringify(original.hash)}`);
  }
  await ready(`location.hash === ${JSON.stringify(original.hash)} &&
    (document.querySelector(".ca-chat-title")?.textContent ?? null) === ${JSON.stringify(original.title)}`, "Original route restored after detail interaction");
  await ready(`JSON.stringify(${viewport}) === ${JSON.stringify(JSON.stringify(original.viewport))}`, "Original viewport and touch mode restored");
  console.log("[PASS] Real Hub detail interaction — shared short-tip style, full refused message, input scrolling and clipboard");
}
