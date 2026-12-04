import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { writeFileSync } from "node:fs";
import { DatabaseSync } from "node:sqlite";
import { join } from "node:path";
import { sleep, waitUntil } from "./harness.mjs";

const longCode = [
  "代码布局 / ASCII layout",
  "  | -> " + "中文 English pipeline / ".repeat(7) + "END",
].join("\n");
const shortCode = "  | -> ok\n  +---+";
const singleText = "one line of text";
const singleCode = "const answer = 42;";
const multiCode = "function answer() {\n  return 42;\n}";
const codeMarkdown = [
  "```text", longCode, "```", "",
  "```", shortCode, "```", "",
  "```text", singleText, "```", "",
  "```js", singleCode, "```", "",
  "```js", multiCode, "```",
].join("\n");
const markdownFile = "code-overflow.md";
const mermaidSource = "flowchart LR\nA --> B";

/** Persist the same Markdown in a real transcript and a workspace file. */
export function seedMarkdownOverflow(hub, agent) {
  writeFileSync(join(agent.cwd, markdownFile), codeMarkdown);
  const id = agent.id;
  const message_id = randomUUID();
  const db = new DatabaseSync(join(hub.home, "state.db"));
  try {
    db.exec("PRAGMA busy_timeout=5000; BEGIN IMMEDIATE");
    const insert = db.prepare("INSERT INTO events (id, ts, schema, type, data, agent_id, message_id) VALUES (?, ?, 1, ?, ?, ?, ?)");
    for (const [type, data] of [
      ["agent.input", { id, message_id, text: codeMarkdown, queued: false }],
      ["agent.turn_started", { id, message_id }],
      ["agent.output", { id, stream: "text", text: [codeMarkdown, "```mermaid\n" + mermaidSource + "\n```", "[打开 Markdown](" + markdownFile + ")"].join("\n\n") }],
      ["agent.turn_completed", { id, message_id, stop_reason: "end_turn" }],
    ]) {
      insert.run(randomUUID(), new Date().toISOString(), type, JSON.stringify(data), id, type === "agent.input" ? message_id : null);
    }
    db.exec("COMMIT");
  } finally {
    db.close();
  }
}

export async function verifyMarkdownCodeOverflow(page, errors = [], touch = false) {
  async function verifyTouchScroll(selector) {
    const target = `[...document.querySelectorAll(${JSON.stringify(selector + " pre")})].find(pre => pre.textContent === ${JSON.stringify(longCode)})`;
    // Wait for font/render before locating the code. A conversation follows its bottom until
    // a reader scrolls, so use actual wheel input to reach earlier code in the conversation.
    const scroll = await page.evaluate(`(async () => {
      await document.fonts.ready;
      const frame = () => new Promise(resolve => requestAnimationFrame(resolve));
      await frame();
      await frame();
      const pre = ${target};
      const convo = pre.closest(".convo");
      if (!convo) {
        pre.scrollIntoView({ block: "center", inline: "nearest", behavior: "instant" });
        return null;
      }
      const box = convo.getBoundingClientRect();
      const rect = pre.getBoundingClientRect();
      const x = Math.round(box.left + 6);
      const y = Math.round(box.top + box.height / 2);
      const hit = document.elementFromPoint(x, y);
      return { x, y, delta: Math.round(rect.top + rect.height / 2 - y),
        hit: !!hit && convo.contains(hit) && !hit.closest("pre") };
    })()`);
    if (scroll && scroll.delta !== 0) {
      assert.ok(scroll.hit, `${selector}: vertical wheel must reach the conversation`);
      await page.mouseWheel(scroll.x, scroll.y, 0, scroll.delta);
    }
    const readState = `(() => {
      const pre = ${target};
      const rect = pre.getBoundingClientRect();
      const x = Math.round(rect.right - rect.width * 0.2);
      const endX = Math.round(rect.left + rect.width * 0.2);
      const y = Math.round(rect.top + rect.height / 2);
      const hits = [x, Math.round((x + endX) / 2), endX].map(px => document.elementFromPoint(px, y));
      const describe = el => el && { tag: el.tagName, className: el.getAttribute("class") };
      const viewport = visualViewport;
      const ancestors = [];
      for (let el = pre; el; el = el.parentElement) {
        const style = getComputedStyle(el);
        ancestors.push({ ...describe(el), touchAction: style.touchAction, overflowX: style.overflowX,
          overflowY: style.overflowY, scrollTop: el.scrollTop, scrollLeft: el.scrollLeft,
          following: el.hasAttribute("data-following") });
      }
      return {
        x, endX, y, rect: rect.toJSON(), hits: hits.map(describe), hittable: hits.every(el => pre.contains(el)),
        width: innerWidth, touchPoints: navigator.maxTouchPoints, focused: describe(document.activeElement),
        viewport: { width: viewport.width, height: viewport.height, scale: viewport.scale,
          offsetLeft: viewport.offsetLeft, offsetTop: viewport.offsetTop },
        scrollLeft: pre.scrollLeft, ancestors,
        pageFits: document.documentElement.scrollWidth <= innerWidth && document.body.scrollWidth <= innerWidth && scrollX === 0,
        convoFits: [...document.querySelectorAll(".convo")].every(el => el.scrollWidth <= el.clientWidth + 1 && el.scrollLeft === 0),
      };
    })()`;
    // A route transition or a delayed scroll-anchor update can move the measured box.
    // Require the actual swipe path to remain hittable at the same coordinates across samples.
    let before = await page.evaluate(readState);
    let stable = false;
    const deadline = Date.now() + 5_000;
    do {
      const previous = before;
      await sleep(40);
      before = await page.evaluate(readState);
      stable = previous.hittable && before.hittable && previous.x === before.x &&
        previous.endX === before.endX && previous.y === before.y;
    } while (!stable && Date.now() < deadline);
    const context = `${selector} touch start: ${JSON.stringify(before)}`;
    assert.equal(before.width, 390, context);
    assert.ok(stable && before.touchPoints > 0 && before.x - before.endX >= 80, context);
    assert.ok(Math.abs(before.viewport.width - 390) <= 1 && before.viewport.scale === 1, context);
    assert.equal(before.scrollLeft, 0, context);
    assert.ok(before.pageFits && before.convoFits, context);

    // Confirm Chromium delivers a trusted touch to this exact pre, then drag left with native input.
    await page.evaluate(`(() => {
      const pre = ${target};
      window.__markdownTouchStart = null;
      document.addEventListener("touchstart", event => {
        window.__markdownTouchStart = { trusted: event.isTrusted, hit: pre.contains(event.target),
          tag: event.target.tagName, x: event.touches[0].clientX, y: event.touches[0].clientY };
      }, { capture: true, passive: true, once: true });
    })()`);
    const { x, endX, y } = before;
    await page.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [{ x, y }] });
    try {
      for (let step = 1; step <= 6; step++) {
        await sleep(25);
        await page.send("Input.dispatchTouchEvent", { type: "touchMove", touchPoints: [{ x: Math.round(x + (endX - x) * step / 6), y }] });
      }
      await sleep(80);
    } finally {
      await page.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
    }
    const start = await page.evaluate(`(() => {
      const start = window.__markdownTouchStart;
      delete window.__markdownTouchStart;
      return start;
    })()`);
    assert.ok(start?.trusted && start.hit, `${context}\nNative touchstart: ${JSON.stringify(start)}`);
    try {
      await waitUntil(page, `(${target})?.scrollLeft > 0`, `Touch gesture scrolled the fenced code in ${selector}`, 5_000, errors);
    } catch (error) {
      throw new Error(`${error.message}\n${context}\nNative touchstart: ${JSON.stringify(start)}\nAfter gesture: ${JSON.stringify(await page.evaluate(readState))}`);
    }
    const after = await page.evaluate(readState);
    assert.ok(after.scrollLeft > 0 && after.pageFits && after.convoFits, `${selector} touch end: ${JSON.stringify({ before, start, after })}`);
    console.log(`[PASS] Real-Hub touch fenced code ${selector} — trusted left swipe scrolled ${after.scrollLeft}px without page overflow`);
  }

  async function verifyBlocks(selector) {
    const expectedBlocks = [longCode, shortCode, singleText, singleCode, multiCode];
    await waitUntil(page, `(() => {
      const blocks = [...document.querySelectorAll(${JSON.stringify(selector + " pre")})];
      return ${JSON.stringify(expectedBlocks)}.every(text => blocks.some(pre => pre.textContent === text));
    })()`, `All fenced blocks rendered in ${selector}`, 10_000, errors);
    const state = await page.evaluate(`(() => {
      const blocks = [...document.querySelectorAll(${JSON.stringify(selector + " pre")})];
      const long = blocks.find(pre => pre.textContent === ${JSON.stringify(longCode)});
      const short = blocks.find(pre => pre.textContent === ${JSON.stringify(shortCode)});
      const rect = long.getBoundingClientRect();
      const prose = long.closest(".prose").getBoundingClientRect();
      const css = getComputedStyle(long);
      const geometry = ${JSON.stringify(expectedBlocks)}.map(text => {
        const pre = blocks.find(el => el.textContent === text);
        const style = getComputedStyle(pre);
        const box = pre.getBoundingClientRect();
        const content = document.createRange();
        content.selectNodeContents(pre);
        const lines = [...content.getClientRects()].filter(rect => rect.width > 0);
        const inset = Math.min(...lines.map(rect => rect.left)) - box.left;
        return {
          text,
          padding: [style.paddingTop, style.paddingRight, style.paddingBottom, style.paddingLeft].map(parseFloat),
          font: parseFloat(style.fontSize),
          weight: Number(style.fontWeight),
          inset,
          contained: box.left >= pre.closest(".prose").getBoundingClientRect().left - 1 && box.right <= pre.closest(".prose").getBoundingClientRect().right + 1,
          lines: lines.length,
          verticalInset: lines[0].top - box.top,
        };
      });
      const range = document.createRange();
      range.setStart(long.firstChild, long.textContent.length - 3);
      range.setEnd(long.firstChild, long.textContent.length);
      const endBefore = range.getBoundingClientRect().right;
      long.scrollLeft = long.scrollWidth;
      const endAfter = range.getBoundingClientRect().right;
      const scrollLeft = long.scrollLeft;
      long.scrollLeft = 0;
      return {
        contained: rect.left >= prose.left && rect.right <= prose.right + 1 && rect.right <= innerWidth + 1,
        overflowX: css.overflowX,
        whiteSpace: css.whiteSpace,
        padding: parseFloat(css.paddingInlineStart),
        radius: parseFloat(css.borderTopLeftRadius),
        client: long.clientWidth,
        width: long.scrollWidth,
        scrollLeft,
        endBefore,
        endAfter,
        right: rect.right,
        shortFits: !!short && short.scrollWidth <= short.clientWidth,
        geometry,
        pageFits: document.documentElement.scrollWidth <= innerWidth && document.body.scrollWidth <= innerWidth,
        convoFits: [...document.querySelectorAll(".convo")].every(el => el.scrollWidth <= el.clientWidth + 1),
      };
    })()`);
    const context = `${selector}: ${JSON.stringify(state)}`;
    assert.equal(state.overflowX, "auto", context);
    assert.equal(state.whiteSpace, "pre", context);
    assert.ok(state.padding > 0 && state.radius > 0, context);
    assert.ok(state.contained && state.pageFits && state.convoFits, context);
    assert.ok(state.width > state.client && state.scrollLeft > 0, context);
    assert.ok(state.endBefore > state.right && state.endAfter <= state.right + 1, context);
    assert.ok(state.shortFits, context);
    for (const block of state.geometry) {
      assert.deepEqual(block.padding, [8, 12, 8, 12], context);
      assert.ok(block.contained && block.inset >= 12 && block.verticalInset >= 6, context);
      assert.ok(block.font > 0 && block.weight >= 400, context);
      if (!block.text.includes("\n")) assert.equal(block.lines, 1, context);
      else assert.ok(block.lines >= block.text.split("\n").length, context);
    }
  }

  await verifyBlocks(".agent-text .prose");
  await verifyBlocks(".bubble .prose");
  await waitUntil(page, '!!document.querySelector(".agent-text .mermaid-diagram svg")', "Mermaid diagram rendered", 10_000, errors);
  if (touch) {
    await verifyTouchScroll(".agent-text .prose");
    await verifyTouchScroll(".bubble .prose");
  }
  await page.evaluate('document.querySelector(".agent-text .mermaid-toggle").click()');
  await waitUntil(page, `document.querySelector(".agent-text .mermaid-block pre")?.textContent === ${JSON.stringify(mermaidSource)}`,
    "Mermaid source preserved", 5_000, errors);
  await page.evaluate('document.querySelector(".agent-text .mermaid-toggle").click()');
  await waitUntil(page, '!!document.querySelector(".agent-text .mermaid-diagram svg")', "Mermaid diagram restored", 5_000, errors);
  await page.evaluate(`document.querySelector('button.file-link[title="${markdownFile}"]').click()`);
  await verifyBlocks(".prose-doc");
  if (touch) await verifyTouchScroll(".prose-doc");
  await page.evaluate(`document.querySelector('[role="dialog"][aria-label="文件查看器"] button[aria-label="关闭"]').click()`);
  await waitUntil(page, `!document.querySelector('[role="dialog"][aria-label="文件查看器"]')`, "Markdown preview closed", 10_000, errors);
  console.log("[PASS] Real-Hub Markdown — reply, user bubble and file preview preserve and scroll fenced code");
}
