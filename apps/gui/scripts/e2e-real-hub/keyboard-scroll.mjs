import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { DatabaseSync } from "node:sqlite";
import { join } from "node:path";
import { hubRequest, waitUntil } from "./harness.mjs";
import { verifyComposerAtViewports } from "./composer-geometry.mjs";

const initialOutput = "Keyboard scroll fixture live reply";
const finalOutput = "Keyboard scroll fixture last delta";
const inputSelector = ".pane .composer textarea";

function append(hub, id, events) {
  const db = new DatabaseSync(join(hub.home, "state.db"));
  try {
    db.exec("PRAGMA busy_timeout=5000; BEGIN IMMEDIATE");
    const insert = db.prepare("INSERT INTO events (id, ts, schema, type, data, agent_id, message_id) VALUES (?, ?, 1, ?, ?, ?, ?)");
    for (const [type, data] of events) {
      insert.run(randomUUID(), new Date().toISOString(), type, JSON.stringify({ id, ...data }), id,
        type === "agent.input" ? data.message_id : null);
    }
    db.exec("COMMIT");
  } finally {
    db.close();
  }
}

export async function createKeyboardScrollFixture(hub, cwd) {
  const created = await hubRequest(hub.port, "POST", "/v1/agents", {
    token: hub.token, body: { name: "Keyboard scroll", plugin: "claude", cwd },
  });
  assert.equal(created.status, 201, created.text);
  const { id } = created.json();
  const message_id = randomUUID();
  const historyId = randomUUID();
  const events = [];
  for (let i = 0; i < 52; i++) {
    const message = i === 1 ? historyId : randomUUID();
    events.push(
      ["agent.input", { message_id: message, text: `History message ${i}`, queued: false }],
      ["agent.turn_started", { message_id: message }],
      ["agent.output", { stream: "text", text: `History reply ${i}\n\n${"A paragraph of conversation history. ".repeat(i < 40 ? 1 : 20)}` }],
      ["agent.turn_completed", { message_id: message, stop_reason: "end_turn" }],
    );
  }
  events.push(
    ["agent.input", { message_id, text: "Continue the conversation", queued: false }],
    ["agent.turn_started", { message_id }],
    ["agent.output", { stream: "text", text: initialOutput }],
  );
  append(hub, id, events);
  return { id, historyId };
}

// The fixture writes real Hub events to SQLite, as the existing transcript E2E fixtures do.
// To exercise the real SSE reducer after the page is mounted, deliberately interrupt its fetch
// so the production reconnect resumes from its last cursor. Hold the parallel transcript GET
// until the persisted output deltas have arrived through the actual Hub's SSE replay.
export const keyboardScrollReplayHook = `(() => {
  const fetch = window.fetch.bind(window);
  let stream, holdPath, release, gate;
  window.__keyboardScrollReplay = {
    begin(path) {
      if (!stream) throw new Error("SSE not connected");
      holdPath = path;
      gate = new Promise(resolve => { release = resolve; });
      stream.abort();
    },
    release() { holdPath = undefined; release?.(); },
  };
  window.fetch = async (input, opts) => {
    const path = typeof input === "string" ? input : "";
    if (path.startsWith("/v1/events?")) {
      stream = new AbortController();
      return fetch(input, { ...opts, signal: stream.signal });
    }
    if (holdPath && path.startsWith(holdPath)) await gate;
    return fetch(input, opts);
  };
})()`;

// A downstream observer records every delivered layout before paint. Waiting for a later
// animation frame would hide precisely the one-frame bottom gap this regression is about.
async function beginProbe(page) {
  await page.evaluate(`(() => {
    window.__keyboardScrollProbe?.observer.disconnect();
    const el = document.querySelector(".convo");
    const input = document.querySelector(${JSON.stringify(inputSelector)});
    const read = () => ({
      top: el.scrollTop, max: el.scrollHeight - el.clientHeight,
      client: el.clientHeight, content: el.scrollHeight, input: input.offsetHeight,
      width: el.clientWidth, following: el.hasAttribute("data-following"),
    });
    const samples = [];
    const observer = new ResizeObserver(() => samples.push(read()));
    observer.observe(el);
    observer.observe(el.firstElementChild);
    window.__keyboardScrollProbe = { observer, read, samples };
  })()`);
  await waitUntil(page, "window.__keyboardScrollProbe.samples.length > 0", "initial scroll geometry", 5_000);
}

const read = page => page.evaluate("window.__keyboardScrollProbe.read()");

async function assertFrames(page, label, historyTop) {
  const frames = await page.evaluate("window.__keyboardScrollProbe.samples.splice(0)");
  assert.ok(frames.length > 0, `${label}: expected observed layout frames`);
  for (const frame of frames) {
    if (historyTop === undefined) {
      assert.equal(frame.following, true, `${label}: lost follow intent ${JSON.stringify(frame)}`);
      assert.ok(Math.abs(frame.max - frame.top) <= 1, `${label}: bottom gap during layout ${JSON.stringify(frame)}`);
    } else {
      assert.equal(frame.following, false, `${label}: rejoined follow without user input ${JSON.stringify(frame)}`);
      assert.ok(Math.abs(frame.top - historyTop) <= 1, `${label}: reading position moved ${JSON.stringify({ historyTop, frame })}`);
    }
  }
  return frames;
}

async function metrics(page, width, height, mobile, landscape = false) {
  const count = await page.evaluate("window.__keyboardScrollProbe.samples.length");
  await page.send("Emulation.setDeviceMetricsOverride", {
    width, height, deviceScaleFactor: 1, mobile,
    ...(mobile ? {
      screenWidth: landscape ? 844 : 390, screenHeight: landscape ? 390 : 844,
      screenOrientation: { type: landscape ? "landscapePrimary" : "portraitPrimary", angle: landscape ? 90 : 0 },
    } : {}),
  });
  await waitUntil(page, `innerWidth === ${width} && innerHeight === ${height} && window.__keyboardScrollProbe.samples.length > ${count}`,
    `scrollport resized to ${width}x${height}`, 5_000);
}

async function type(page, value) {
  const count = await page.evaluate("window.__keyboardScrollProbe.samples.length");
  await page.evaluate(`(() => { const input = document.querySelector(${JSON.stringify(inputSelector)}); input.focus(); input.select(); })()`);
  await page.send("Input.insertText", { text: value });
  await waitUntil(page, `document.querySelector(${JSON.stringify(inputSelector)}).value === ${JSON.stringify(value)} && window.__keyboardScrollProbe.samples.length > ${count}`,
    "typed text changed real composer geometry", 5_000);
}

async function wheel(page, deltaY) {
  const point = await page.evaluate(`(() => {
    const el = document.querySelector(".convo");
    const box = el.getBoundingClientRect();
    const x = Math.round(box.left + 6), y = Math.round(box.top + box.height / 2);
    const hit = document.elementFromPoint(x, y);
    return { x, y, hit: !!hit && hit.closest(".convo") === el };
  })()`);
  assert.ok(point.hit, `wheel must hit the conversation scrollport: ${JSON.stringify(point)}`);
  await beginGesture(page);
  await page.mouseWheel(point.x, point.y, 0, deltaY);
  await endGesture(page, "wheel", Math.sign(deltaY));
}

async function beginGesture(page) {
  await page.evaluate(`(() => {
    const probe = window.__keyboardScrollProbe;
    probe.gestureCleanup?.abort();
    const cleanup = new AbortController();
    probe.gestureCleanup = cleanup;
    probe.previousGesture = probe.gestureEvents;
    probe.gestureEvents = [{ type: "start", time: performance.now(), ...probe.read() }];
    const el = document.querySelector(".convo");
    for (const type of ["wheel", "touchstart", "touchmove", "touchend", "touchcancel", "scroll", "scrollend"]) {
      el.addEventListener(type, event => {
        if ((type === "scroll" || type === "scrollend") && event.target !== el) return;
        probe.gestureEvents.push({ type, trusted: event.isTrusted, time: event.timeStamp,
          deltaY: event.deltaY, touchY: event.changedTouches?.[0]?.clientY, ...probe.read() });
      }, { capture: true, passive: true, signal: cleanup.signal });
    }
  })()`);
}

async function endGesture(page, inputType, direction = 0) {
  try {
    const completed = `(() => {
      const probe = window.__keyboardScrollProbe;
      const events = probe.gestureEvents;
      const endIndex = events.findLastIndex(event => event.type === "scrollend");
      if (endIndex < 0) return false;
      const end = events[endIndex];
      const inputType = ${JSON.stringify(inputType ?? null)};
      const direction = ${direction};
      if (!end.trusted || end.time < events[0].time || end.top !== probe.read().top) return false;
      // Chromium can deliver the final scroll notification after scrollend in the same frame.
      // Require the exact end timestamp and position; a later scroll needs its own scrollend.
      if (!events.slice(endIndex + 1).every(event => event.type === "scroll" && event.trusted &&
        event.time === end.time && event.top === end.top)) return false;
      return inputType === null || events.slice(0, endIndex).some(event =>
        event.type === inputType && event.trusted && event.time >= events[0].time && event.time <= end.time &&
        (direction === 0 || Math.sign(end.top - event.top) === direction));
    })()`;
    await waitUntil(page, completed, "user scroll gesture completed", 5_000);
  } catch (error) {
    const state = await page.evaluate("({ current: window.__keyboardScrollProbe.read(), gesture: window.__keyboardScrollProbe.gestureEvents, previousGesture: window.__keyboardScrollProbe.previousGesture })");
    throw new Error(`${error.message}\nGesture: ${JSON.stringify(state)}`, { cause: error });
  } finally {
    await page.evaluate("window.__keyboardScrollProbe.gestureCleanup.abort()");
  }
}

async function scrollKey(page, key, windowsVirtualKeyCode) {
  await page.evaluate('document.querySelector(".convo").focus({ preventScroll: true })');
  await beginGesture(page);
  await page.send("Input.dispatchKeyEvent", { type: "rawKeyDown", key, code: key, windowsVirtualKeyCode });
  await page.send("Input.dispatchKeyEvent", { type: "keyUp", key, code: key, windowsVirtualKeyCode });
  await endGesture(page);
}

async function swipeToHistory(page) {
  const { x, y, endY } = await page.evaluate(`(() => {
    const box = document.querySelector(".convo").getBoundingClientRect();
    return { x: Math.round(box.left + box.width / 2), y: Math.round(box.top + box.height / 4), endY: Math.round(box.top + box.height * 3 / 4) };
  })()`);
  assert.ok(endY - y > 100, "touch gesture needs a real conversation viewport");
  await beginGesture(page);
  await page.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x, y }] });
  try {
    for (let i = 1; i <= 6; i++) {
      await page.send("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x, y: Math.round(y + (endY - y) * i / 6) }] });
    }
  } finally {
    await page.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  }
  // A generic scrollend can be left over from layout or arrive while the finger is down.
  // Wait for the native touch release and its final scrollend before sending another input.
  // Chromium keeps dispatching scroll events during a touchscreen fling after touchEnd.
  await endGesture(page, "touchend");
}

async function dragThumb(page, toBottom) {
  await waitUntil(page, `(() => {
    const el = document.querySelector(".convo");
    const track = document.querySelector('[data-convo-wrap] > [aria-hidden="true"]');
    const box = track.getBoundingClientRect(), thumb = track.firstElementChild.getBoundingClientRect();
    const expected = (box.height - thumb.height) * el.scrollTop / (el.scrollHeight - el.clientHeight);
    return Math.abs(thumb.top - box.top - expected) <= 1;
  })()`, "custom scrollbar reflects the current scroll position", 5_000);
  const { x, y, endY } = await page.evaluate(`(() => {
    const track = document.querySelector('[data-convo-wrap] > [aria-hidden="true"]');
    const box = track.getBoundingClientRect(), thumb = track.firstElementChild.getBoundingClientRect();
    return { x: thumb.left + thumb.width / 2, y: thumb.top + thumb.height / 2,
      endY: ${toBottom} ? box.bottom - thumb.height / 2 : box.top + box.height / 2 };
  })()`);
  assert.ok(Math.abs(y - endY) > 40, "custom scrollbar thumb has room to move");
  await beginGesture(page);
  await page.mouseMove(x, y);
  await page.send("Input.dispatchMouseEvent", { type: "mousePressed", x, y, button: "left", buttons: 1, clickCount: 1 });
  try {
    await page.send("Input.dispatchMouseEvent", { type: "mouseMoved", x, y: endY, buttons: 1 });
  } finally {
    await page.send("Input.dispatchMouseEvent", { type: "mouseReleased", x, y: endY, button: "left", clickCount: 1 });
  }
  await endGesture(page);
}

const assertBrowsing = (page, label) => waitUntil(page,
  "(() => { const s = window.__keyboardScrollProbe.read(); return !s.following && s.max - s.top > 150; })()", label, 5_000);
async function assertFollowing(page, label) {
  try {
    await waitUntil(page,
      "(() => { const s = window.__keyboardScrollProbe.read(); return s.following && Math.abs(s.max - s.top) <= 1; })()", label, 5_000);
  } catch (error) {
    const state = await page.evaluate("({ current: window.__keyboardScrollProbe.read(), gesture: window.__keyboardScrollProbe.gestureEvents, previousGesture: window.__keyboardScrollProbe.previousGesture })");
    throw new Error(`${error.message}\nGesture: ${JSON.stringify(state)}`, { cause: error });
  }
}

async function focus(page) {
  await page.evaluate(`document.querySelector(${JSON.stringify(inputSelector)}).focus()`);
}

async function clearDraft(page, waitForResize = true) {
  const before = waitForResize ? await read(page) : null;
  await page.evaluate(`(() => {
    const input = document.querySelector(${JSON.stringify(inputSelector)});
    if (!input) return;
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value").set.call(input, "");
    input.dispatchEvent(new Event("input", { bubbles: true }));
    input.blur();
  })()`);
  if (before) {
    await waitUntil(page, `window.__keyboardScrollProbe.read().input < ${before.input} && window.__keyboardScrollProbe.samples.some(frame => frame.input < ${before.input})`,
      "cleared composer resized in a layout frame", 5_000);
  }
}

export async function verifyKeyboardScroll(page, hub, fixture, mobile, errors) {
  const width = mobile ? 390 : 1280;
  const height = mobile ? 844 : 800;
  const shrinks = mobile ? [760, 680, 580, 480, 380, 300, 420, 520, 680, height] : [700, 560, 680, height];
  await verifyComposerAtViewports(page, fixture.id, mobile, errors);
  await page.evaluate(`location.hash = ${JSON.stringify(`#/s/${fixture.id}`)}`);
  await waitUntil(page, `(() => {
    const el = document.querySelector(".convo");
    return el?.innerText.includes(${JSON.stringify(initialOutput)}) && el.scrollHeight - el.clientHeight > 800 &&
      el.scrollHeight - el.clientHeight - el.scrollTop <= 1 && !!document.querySelector(${JSON.stringify(inputSelector)});
  })()`, "scroll fixture rendered at bottom", 15_000, errors);
  await beginProbe(page);
  try {
    await focus(page);
    const empty = await read(page);
    for (const h of shrinks) {
      await metrics(page, width, h, mobile);
      if (mobile && h === 300) {
        assert.equal(await page.evaluate('document.documentElement.classList.contains("ca-keyboard")'), true,
          "portrait screen stays in the keyboard state even when the viewport is wider than tall");
      }
    }
    await assertFrames(page, "viewport opening and closing while following");
    const multiline = "Real composer wraps naturally while output grows. ".repeat(12);
    await type(page, multiline);
    const grown = await read(page);
    assert.ok(grown.input > empty.input + 16 && grown.client < empty.client - 16, JSON.stringify({ empty, grown }));
    await assertFrames(page, "real composer wrapping at the bottom");

    if (mobile) {
      // A solo session displays its topic. Get a real live event cursor by changing that
      // topic before appending the unsent persisted output deltas.
      const topic = "Keyboard scroll replay";
      const renamed = await hubRequest(hub.port, "POST", `/v1/agents/${fixture.id}/topic`, {
        token: hub.token, body: { topic },
      });
      assert.equal(renamed.status, 200, renamed.text);
      assert.equal(renamed.json().id, fixture.id);
      assert.equal(renamed.json().topic, topic);
      await waitUntil(page, `document.querySelector(".ca-chat-head .ca-chat-title")?.textContent === ${JSON.stringify(topic)}`,
        "live solo conversation topic event", 5_000, errors);
      const before = await read(page);
      append(hub, fixture.id, [
        ["agent.output", { stream: "text", text: "\n\n" + "More streamed text in the conversation.\n\n".repeat(12) }],
        ["agent.output", { stream: "text", text: finalOutput }],
      ]);
      await page.evaluate(`window.__keyboardScrollReplay.begin(${JSON.stringify(`/v1/agents/${fixture.id}/transcript`)})`);
      try {
        const deadline = Date.now() + 8_000;
        let visible = false;
        let step = 0;
        let wrapped = true;
        const duringReplay = [760, 680, 580, 480, 420, 520, 680, height];
        // Keep changing real viewport dimensions while the SSE reconnect and output flush run.
        while (!visible && Date.now() < deadline) {
          await metrics(page, width, duringReplay[step % duringReplay.length], mobile);
          if (step++ % 4 === 0) {
            wrapped = !wrapped;
            await type(page, wrapped ? multiline : "One line while the reply grows");
          }
          visible = await page.evaluate(`document.querySelector(".convo").innerText.includes(${JSON.stringify(finalOutput)})`);
        }
        assert.ok(visible, "persisted output deltas reached the mounted conversation through real SSE replay");
        await waitUntil(page, `window.__keyboardScrollProbe.samples.some(frame => frame.content > ${before.content + 100})`, "stream growth produced a layout frame", 5_000);
        const frames = await assertFrames(page, "streamed output and keyboard animation while composer is wrapped");
        assert.ok(frames.some(frame => frame.content > before.content + 100), "expected actual streamed content growth");
      } finally {
        await page.evaluate("window.__keyboardScrollReplay.release()");
      }
      if (await page.evaluate("innerHeight") !== height) {
        await metrics(page, width, height, mobile);
        await assertFrames(page, "keyboard closes after output growth");
      }
      if ((await read(page)).input < grown.input - 16) {
        await type(page, multiline);
        await assertFrames(page, "composer wrapped after replay");
      }

      await metrics(page, 844, 390, true, true);
      assert.equal(await page.evaluate('document.documentElement.classList.contains("ca-keyboard")'), false);
      await metrics(page, width, height, mobile);
      await assertFrames(page, "portrait and landscape keep following");
      await page.send("Emulation.setPageScaleFactor", { pageScaleFactor: 1.4 });
      await waitUntil(page, 'visualViewport.scale > 1.01 && !document.documentElement.style.getPropertyValue("--app-height") && !document.documentElement.classList.contains("ca-keyboard")',
        "pinch zoom is not a keyboard", 5_000, errors);
      await page.send("Emulation.setPageScaleFactor", { pageScaleFactor: 1 });
      await waitUntil(page, 'visualViewport.scale === 1 && !!document.documentElement.style.getPropertyValue("--app-height")', "pinch zoom reset", 5_000, errors);
    }

    await clearDraft(page);
    await waitUntil(page, `window.__keyboardScrollProbe.read().input < ${grown.input}`, "cleared composer shrinks again", 5_000);
    await assertFrames(page, "composer shrinks while following");

    // Exercise genuine input paths separately from the resize loop. Every one must
    // be able to release or explicitly resume the anchor without relying on viewport motion.
    if (mobile) {
      await swipeToHistory(page);
      await assertBrowsing(page, "native touch swipe releases follow");
      await wheel(page, 99999);
      await assertFollowing(page, "wheel returns from touch browsing");
    } else {
      await scrollKey(page, "PageUp", 33);
      await assertBrowsing(page, "keyboard PageUp releases follow");
      await scrollKey(page, "End", 35);
      await assertFollowing(page, "keyboard End resumes follow");
      await dragThumb(page, false);
      await assertBrowsing(page, "custom scrollbar drag releases follow");
      await dragThumb(page, true);
      await assertFollowing(page, "custom scrollbar drag resumes follow");
    }
    await wheel(page, -420);
    await waitUntil(page, "(() => { const s = window.__keyboardScrollProbe.read(); return s.max - s.top > 150 && s.top > 100; })()",
      "user scrolled up to read history", 5_000, errors);
    const history = await read(page);
    await beginProbe(page);
    await focus(page);
    for (const h of shrinks) await metrics(page, width, h, mobile);
    await type(page, multiline);
    await assertFrames(page, "history remains in place through viewport and composer resize", history.top);
    await clearDraft(page);
    await waitUntil(page, `window.__keyboardScrollProbe.read().input < ${grown.input}`, "history composer shrinks", 5_000);
    await assertFrames(page, "history remains in place when composer shrinks", history.top);
    if (mobile) {
      await wheel(page, -2000);
      await assertBrowsing(page, "reader moves further into history before orientation change");
      await metrics(page, 844, 390, true, true);
      await metrics(page, width, height, mobile);
      const frames = await page.evaluate("window.__keyboardScrollProbe.samples.splice(0)");
      assert.ok(frames.length > 0);
      // Wrapping changes the reading anchor's absolute position, but cannot re-enable follow.
      for (const frame of frames) assert.equal(frame.following, false, JSON.stringify(frame));
      await assertBrowsing(page, "history stays detached after portrait/landscape reflow");
    }
    await wheel(page, 99999);
    await waitUntil(page, "(() => { const s = window.__keyboardScrollProbe.read(); return s.max - s.top <= 1; })()", "actual scrolling resumes bottom follow", 5_000, errors);
    await beginProbe(page);
    await metrics(page, width, shrinks[0], mobile);
    await metrics(page, width, height, mobile);
    await assertFrames(page, "resumed follow stays pinned");

    if (mobile) {
      // This deep link is older than the initial 50-entry server page. On leaving and returning
      // without the link, the saved anchor must restore the same paginated reading position.
      const target = `[data-turn="${fixture.historyId}"]`;
      const route = `#/s/${fixture.id}`;
      await page.evaluate(`location.hash = ${JSON.stringify(`${route}/m/${fixture.historyId}`)}`);
      await waitUntil(page, `(() => {
        const el = document.querySelector(${JSON.stringify(target)});
        const scroller = document.querySelector(".convo");
        return el && !scroller.hasAttribute("data-following") && Math.abs(el.getBoundingClientRect().top - scroller.getBoundingClientRect().top) < 48;
      })()`, "deep link loaded older history", 10_000, errors);
      assert.ok(await page.evaluate(`(() => {
        const execution = document.querySelector(${JSON.stringify(target)});
        const receipt = document.querySelector('[data-receipt="${fixture.historyId}"]');
        return receipt && Number(receipt.dataset.entry) < Number(execution.dataset.entry);
      })()`), "deep link preserves independent receipt and execution seq anchors");
      const offset = await page.evaluate(`document.querySelector(${JSON.stringify(target)}).getBoundingClientRect().top - document.querySelector(".convo").getBoundingClientRect().top`);
      await page.evaluate('location.hash = "#/new"');
      await waitUntil(page, '!!document.querySelector(".home-composer")', "left paginated session", 5_000, errors);
      await page.evaluate(`location.hash = ${JSON.stringify(route)}`);
      await waitUntil(page, `(() => {
        const el = document.querySelector(${JSON.stringify(target)});
        const scroller = document.querySelector(".convo");
        return el && !scroller.hasAttribute("data-following") && Math.abs(el.getBoundingClientRect().top - scroller.getBoundingClientRect().top - ${offset}) <= 2;
      })()`, "paginated history anchor restored after session switch", 10_000, errors);
      await beginProbe(page);
      const restored = await read(page);
      await metrics(page, width, 580, mobile);
      await metrics(page, width, height, mobile);
      await assertFrames(page, "restored history survives keyboard resize", restored.top);
    }
  } finally {
    await clearDraft(page, false);
    await page.evaluate("window.__keyboardScrollProbe?.observer.disconnect()");
  }
  console.log(`[PASS] Real-Hub ${mobile ? "narrow" : "wide"} Chromium — scroll anchor follows each observed layout and preserves history`);
}
