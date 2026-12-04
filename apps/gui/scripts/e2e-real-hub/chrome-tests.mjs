import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { existsSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { DatabaseSync } from "node:sqlite";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { verifyMobileComposerLayout } from "./composer-geometry.mjs";
import { createKeyboardScrollFixture, keyboardScrollReplayHook, verifyKeyboardScroll } from "./keyboard-scroll.mjs";
import { createWorkContext, verifyConversationActivity, verifyWorkContext } from "./work-context.mjs";
import { launchCdpBrowser } from "../cdp-browser.mjs";
import {
  activeDocumentStream,
  assertNoLegacyCopy,
  eventDocument,
  hubRequest,
  noSandbox,
  sleep,
  startGuiProxyServer,
  trackEventDocuments,
  waitForEventWire,
  waitUntil,
} from "./harness.mjs";

/**
 * Verifies real-DOM v0.6.1 UX contracts on an active wide desktop session page:
 * - No layout-jumping `.composer-hint` row
 * - Distinct user bubble vs code block color tokens
 * - Real file tree -> sample.py -> floating non-blocking FileViewer -> VS Code code folding toggle
 */
async function verifySessionUxAndFloatingViewer(page, consoleErrors) {
  const hintCount = await page.evaluate("document.querySelectorAll('.composer-hint').length");
  assert.equal(hintCount, 0, "Layout-jumping .composer-hint row must not exist under session composer");

  // Guard against bundler dropping session/composer/rail stylesheets in production builds:
  // verify real computed styles and bounding boxes, not just DOM text presence.
  const layoutState = await page.evaluate(`(() => {
    const pane = document.querySelector(".pane");
    const topbar = document.querySelector(".pane > .topbar");
    const composer = document.querySelector(".composer");
    const textarea = composer?.querySelector("textarea");
    const bar = composer?.querySelector(".bar");
    const sendBtn = bar?.querySelector("button.send");
    const firstBarChild = bar?.firstElementChild;
    const rail = document.querySelector(".pane .rail");
    const paneCs = pane ? getComputedStyle(pane) : null;
    const compCs = composer ? getComputedStyle(composer) : null;
    const taCs = textarea ? getComputedStyle(textarea) : null;
    const barCs = bar ? getComputedStyle(bar) : null;
    const railCs = rail ? getComputedStyle(rail) : null;
    const topRect = topbar?.getBoundingClientRect();
    const firstRect = firstBarChild?.getBoundingClientRect();
    const sendRect = sendBtn?.getBoundingClientRect();
    return {
      paneDisplay: paneCs?.display,
      paneFlexDir: paneCs?.flexDirection,
      panePos: paneCs?.position,
      topbarTop: topRect ? Math.round(topRect.top) : -1,
      topbarHeight: topRect ? Math.round(topRect.height) : 0,
      composerDisplay: compCs?.display,
      composerRadius: compCs ? parseFloat(compCs.borderTopLeftRadius) : 0,
      composerBorderW: compCs ? parseFloat(compCs.borderTopWidth) : 0,
      taBorderStyle: taCs?.borderTopStyle,
      taResize: taCs?.resize,
      barDisplay: barCs?.display,
      barWrap: barCs?.flexWrap,
      barRowDelta: firstRect && sendRect ? Math.abs(Math.round(firstRect.top - sendRect.top)) : 999,
      sendRightOfChips: !!(firstRect && sendRect && sendRect.left > firstRect.left),
      railPos: railCs?.position ?? null,
    };
  })()`);
  assert.equal(layoutState.paneDisplay, "flex", `Session .pane lost flex layout: ${JSON.stringify(layoutState)}`);
  assert.equal(layoutState.paneFlexDir, "column", `Session .pane lost column flex: ${JSON.stringify(layoutState)}`);
  assert.equal(layoutState.panePos, "relative", `Session .pane lost position:relative: ${JSON.stringify(layoutState)}`);
  assert.ok(
    layoutState.topbarTop >= 0 && layoutState.topbarTop < 120 && layoutState.topbarHeight >= 36,
    `Session .topbar missing or pushed off-screen: ${JSON.stringify(layoutState)}`,
  );
  assert.equal(layoutState.composerDisplay, "flex", `Session .composer lost card layout: ${JSON.stringify(layoutState)}`);
  assert.ok(layoutState.composerRadius >= 12, `Session .composer lost rounded card radius: ${JSON.stringify(layoutState)}`);
  assert.ok(layoutState.composerBorderW >= 1, `Session .composer lost card border: ${JSON.stringify(layoutState)}`);
  assert.equal(layoutState.taBorderStyle, "none", `Session .composer textarea reverted to raw bordered input: ${JSON.stringify(layoutState)}`);
  assert.equal(layoutState.taResize, "none", `Session .composer textarea reverted to resizable handle: ${JSON.stringify(layoutState)}`);
  assert.equal(layoutState.barDisplay, "flex", `Session .composer .bar lost horizontal flex: ${JSON.stringify(layoutState)}`);
  assert.equal(layoutState.barWrap, "nowrap", `Session .composer .bar wrapped vertically: ${JSON.stringify(layoutState)}`);
  assert.ok(
    layoutState.barRowDelta <= 16 && layoutState.sendRightOfChips,
    `Session .composer .bar controls collapsed onto separate rows: ${JSON.stringify(layoutState)}`,
  );
  if (layoutState.railPos !== null) {
    assert.ok(
      layoutState.railPos === "absolute" || layoutState.railPos === "fixed",
      `Session .rail dropped into normal document flow (position=${layoutState.railPos}): ${JSON.stringify(layoutState)}`,
    );
  }

  const tokens = await page.evaluate(`(() => {
    const cs = getComputedStyle(document.documentElement);
    return {
      bubble: cs.getPropertyValue('--color-user-bubble').trim(),
      code: cs.getPropertyValue('--color-code-bg').trim(),
    };
  })()`);
  assert.ok(tokens.bubble.length > 0 && tokens.code.length > 0, `Expected non-empty color tokens, got ${JSON.stringify(tokens)}`);
  assert.notEqual(
    tokens.bubble.toLowerCase(),
    tokens.code.toLowerCase(),
    `--color-user-bubble (${tokens.bubble}) and --color-code-bg (${tokens.code}) must be visually distinct`,
  );

  // Open the right tool column if closed, then switch to 文件 tab and open sample.py.
  await page.evaluate(`(() => {
    const btn = document.querySelector('button[aria-label="工具与浏览器"]');
    if (btn && btn.getAttribute('aria-pressed') !== 'true') btn.click();
  })()`);
  await waitUntil(
    page,
    '!!document.querySelector(".tool-column")',
    "Right tool column opened on session page",
    10_000,
    consoleErrors,
  );
  await page.evaluate(`(() => {
    const tab = [...document.querySelectorAll('.tool-head [role="tab"], .tool-head button')]
      .find((el) => (el.textContent || '').trim() === '文件');
    if (tab && tab.getAttribute('aria-selected') !== 'true') tab.click();
  })()`);
  await waitUntil(
    page,
    `[...document.querySelectorAll('.fv-node .name')].some((el) => el.textContent?.trim() === 'sample.py')`,
    "sample.py appeared in real FilesPane tree",
    10_000,
    consoleErrors,
  );
  await page.evaluate(`(() => {
    const node = [...document.querySelectorAll('.fv-node')].find(
      (el) => el.querySelector('.name')?.textContent?.trim() === 'sample.py',
    );
    if (!node) throw new Error('Missing sample.py node');
    node.click();
  })()`);
  await waitUntil(
    page,
    '!!document.querySelector(\'button[aria-label="放大"]\') && document.body.innerText.includes("def demo_fold")',
    "sample.py loaded in FilesPane preview",
    10_000,
    consoleErrors,
  );

  // Open floating FileViewer and verify backdrop is non-blocking (pointer-events: none) + code folding works.
  await page.evaluate(`document.querySelector('button[aria-label="放大"]').click()`);
  await waitUntil(
    page,
    '!!document.querySelector(\'[role="dialog"][aria-label="文件查看器"] button[aria-label="折叠第 1 行"]\')',
    "Floating FileViewer opened and loaded sample.py with line-1 fold chevron",
    10_000,
    consoleErrors,
  );
  const viewerState = await page.evaluate(`(() => {
    const dlg = document.querySelector('[role="dialog"][aria-label="文件查看器"]');
    const backdrop = dlg?.parentElement;
    return {
      backdropPointerEvents: backdrop ? getComputedStyle(backdrop).pointerEvents : null,
      dialogPointerEvents: dlg ? getComputedStyle(dlg).pointerEvents : null,
      hasFoldBtn: !!dlg?.querySelector('button[aria-label="折叠第 1 行"]'),
    };
  })()`);
  assert.equal(
    viewerState.backdropPointerEvents,
    "none",
    `Floating FileViewer backdrop must not block scrolling chat behind, got ${JSON.stringify(viewerState)}`,
  );
  assert.equal(viewerState.dialogPointerEvents, "auto");
  assert.equal(viewerState.hasFoldBtn, true, "Python function in sample.py must expose fold chevron on line 1");

  // Toggle fold on line 1 and confirm folded placeholder pill appears, then unfold and close.
  await page.evaluate(`document.querySelector('[role="dialog"][aria-label="文件查看器"] button[aria-label="折叠第 1 行"]').click()`);
  await waitUntil(
    page,
    '!!document.querySelector(\'[role="dialog"][aria-label="文件查看器"] button[aria-label="展开第 1 行"]\')',
    "Python function folded and shows expand toggle",
    10_000,
    consoleErrors,
  );
  const foldedText = await page.evaluate(`document.querySelector('[role="dialog"][aria-label="文件查看器"]').innerText`);
  assert.ok(/…\s*\d+\s*行/.test(foldedText), `Expected folded placeholder pill in viewer, got:\n${foldedText}`);
  await page.evaluate(`document.querySelector('[role="dialog"][aria-label="文件查看器"] button[aria-label="展开第 1 行"]').click()`);
  await waitUntil(
    page,
    '!!document.querySelector(\'[role="dialog"][aria-label="文件查看器"] button[aria-label="折叠第 1 行"]\')',
    "Python function unfolded back to expanded state",
    10_000,
    consoleErrors,
  );
  await page.evaluate(`document.querySelector('[role="dialog"][aria-label="文件查看器"] button[aria-label="关闭"]').click()`);
  await waitUntil(
    page,
    '!document.querySelector(\'[role="dialog"][aria-label="文件查看器"]\')',
    "Floating FileViewer closed cleanly",
    10_000,
    consoleErrors,
  );
}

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
function seedMarkdownOverflow(hub, agent) {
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
    // Wait for font/render and scroll-anchor updates before reading coordinates in the phone viewport.
    await page.evaluate(`(async () => {
      await document.fonts.ready;
      const frame = () => new Promise(resolve => requestAnimationFrame(resolve));
      await frame();
      ${target}.scrollIntoView({ block: "center", inline: "nearest", behavior: "instant" });
      await frame();
      await frame();
    })()`);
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

async function verifyHubSettingsLayout(page, errors, expectWrap = false) {
  const selector = '[role="group"][aria-label="配对客户端权限"]';
  await waitUntil(page, `!!document.querySelector(${JSON.stringify(selector)})`, "Pairing permission control rendered", 10_000, errors);
  await page.evaluate("document.fonts.ready.then(() => true)");
  const state = await page.evaluate(`(() => {
    const group = document.querySelector(${JSON.stringify(selector)});
    const action = group.parentElement.querySelector('[data-action="link-invite"]');
    const actions = group.parentElement;
    const hub = document.querySelector('[data-role="hub"]');
    const card = hub.closest(".setting-card");
    const root = document.documentElement;
    const previousSize = root.dataset.fontSize;
    const rect = el => el.getBoundingClientRect();
    const inside = (el, parent) => {
      const a = rect(el), b = rect(parent);
      return a.left >= b.left - 1 && a.right <= b.right + 1 &&
        a.top >= b.top - 1 && a.bottom <= b.bottom + 1;
    };
    const rowStyle = getComputedStyle(hub);
    const cardStyle = getComputedStyle(card);
    const surface = {
      rowBackground: rowStyle.backgroundColor,
      rowImage: rowStyle.backgroundImage,
      cardImage: cardStyle.backgroundImage,
      cardRadius: parseFloat(cardStyle.borderTopLeftRadius),
      cardOverflow: cardStyle.overflow,
      contained: inside(hub, card),
    };
    try {
      return { surface, layouts: ["md", "xl"].map(size => {
        root.dataset.fontSize = size;
        const buttons = [...group.querySelectorAll(":scope > button")];
        const items = buttons.map(button => {
          const box = rect(button);
          const style = getComputedStyle(button);
          const range = document.createRange();
          range.selectNodeContents(button);
          return {
            top: box.top, height: box.height, width: box.width,
            font: parseFloat(style.fontSize), weight: Number(style.fontWeight),
            radius: parseFloat(style.borderTopLeftRadius),
            lines: range.getClientRects().length,
            contained: inside(button, group),
          };
        });
        const groupBox = rect(group), actionBox = rect(action);
        const gap = parseFloat(getComputedStyle(actions).columnGap);
        return {
          size, items,
          trackFits: inside(group, actions) && inside(action, actions),
          fitsTogether: groupBox.width + actionBox.width + gap <= rect(actions).width + 0.5,
          wrapped: actionBox.top >= groupBox.bottom,
          centerDifference: Math.abs(groupBox.top + groupBox.height / 2 - actionBox.top - actionBox.height / 2),
          actionFont: parseFloat(getComputedStyle(action).fontSize),
        };
      }) };
    } finally {
      if (previousSize === undefined) delete root.dataset.fontSize;
      else root.dataset.fontSize = previousSize;
    }
  })()`);
  const context = JSON.stringify(state);
  assert.equal(state.surface.rowBackground, "rgba(0, 0, 0, 0)", context);
  assert.equal(state.surface.rowImage, "none", context);
  assert.notEqual(state.surface.cardImage, "none", context);
  assert.ok(state.surface.cardRadius >= 20 && state.surface.contained, context);
  assert.equal(state.surface.cardOverflow, "visible", context);
  for (const layout of state.layouts) {
    const [write, admin] = layout.items;
    assert.equal(layout.items.length, 2, context);
    assert.ok(Math.abs(write.top - admin.top) < 1 && Math.abs(write.height - admin.height) < 1, context);
    assert.ok(Math.abs(write.width - admin.width) < 1, context);
    assert.ok(layout.trackFits, context);
    assert.equal(layout.wrapped, !layout.fitsTogether, context);
    if (!layout.wrapped) assert.ok(layout.centerDifference < 1, context);
    for (const item of layout.items) {
      assert.ok(item.contained && item.radius >= item.height / 2, context);
      assert.equal(item.lines, 1, context);
      assert.equal(item.weight, 500, context);
      assert.equal(item.font, layout.size === "md" ? 12 : 15, context);
    }
    assert.equal(layout.actionFont, layout.size === "md" ? 13 : 16.25, context);
  }
  if (expectWrap) assert.ok(state.layouts.some(layout => layout.wrapped), context);
  const selection = await page.evaluate(`(() => {
    const group = document.querySelector(${JSON.stringify(selector)});
    const buttons = [...group.querySelectorAll(":scope > button")];
    const selected = buttons.findIndex(button => button.getAttribute("aria-pressed") === "true");
    const oldWidth = group.getBoundingClientRect().width;
    buttons[1 - selected].click();
    return { selected, oldWidth };
  })()`);
  await waitUntil(page, `document.querySelector(${JSON.stringify(selector)}).children[${1 - selection.selected}].getAttribute("aria-pressed") === "true"`,
    "Pairing permission selection changed", 5_000, errors);
  await waitUntil(page, `(() => {
    const active = document.querySelector(${JSON.stringify(selector)}).querySelector("button.active[aria-pressed=true]");
    return !!active && getComputedStyle(active).boxShadow !== "none" && getComputedStyle(active).backgroundColor !== "rgba(0, 0, 0, 0)";
  })()`, "Selected permission capsule rendered", 5_000, errors);
  assert.ok(Math.abs(await page.evaluate(`document.querySelector(${JSON.stringify(selector)}).getBoundingClientRect().width`) - selection.oldWidth) < 1,
    "Changing permission must preserve track width");
  await page.evaluate(`document.querySelector(${JSON.stringify(selector)}).children[${selection.selected}].click()`);
  console.log("[PASS] Real-Hub settings — rounded Hub surface and stable pairing permission track");
}

/** Test 3 & 4 — Real Headless Chrome DOM (Desktop 1280x800 + Mobile 390x844) against REAL Hub */
/** Open the persisted command on the shared session and reveal the beginning of its long output. */
export async function verifyCommandLogChrome(page, consoleErrors = []) {
  const processToggle = '.ca-proc-toggle';
  await waitUntil(page, `!!document.querySelector('${processToggle}')`, "Command process row loaded", 10_000, consoleErrors);
  await page.evaluate(`document.querySelector('${processToggle}').click()`);
  await waitUntil(page, `document.body.innerText.includes('退出 7') && document.body.innerText.includes('COMMAND_LOG_E2E_START')`, "Historical command title and exit code shown", 10_000, consoleErrors);
  await page.evaluate(`document.querySelector('button[aria-label="展开详情"]').click()`);
  await waitUntil(page, `[...document.querySelectorAll('pre.out')].some(el => el.textContent.includes('COMMAND_LOG_E2E_END'))`, "Command output tail loaded", 10_000, consoleErrors);
  assert.equal(await page.evaluate(`[...document.querySelectorAll('pre.out')].some(el => el.textContent.includes('COMMAND_LOG_E2E_START'))`), false);
  await page.evaluate(`[...document.querySelectorAll('button')].find(el => el.textContent.includes('展开前面')).click()`);
  await waitUntil(page, `[...document.querySelectorAll('pre.out')].some(el => el.textContent.includes('COMMAND_LOG_E2E_START') && el.textContent.includes('COMMAND_LOG_E2E_END')) && document.body.innerText.includes('退出码 7') && [...document.querySelectorAll('pre.out')].some(el => el.textContent.includes('COMMAND_LOG_E2E_FINAL_REPORT'))`, "Complete persisted command output and exit code shown", 10_000, consoleErrors);
  console.log("[PASS] Real-Hub Chrome command log — title, failure, exit code and expandable full output");
}

/** The portrait run is a narrow browser check; it exercises the shared renderer, not Android native saving. */
export async function verifyPdfChrome(page, errors = [], expectedPdf) {
  await waitUntil(page, `!!document.querySelector('[title="large-multipage-report.pdf"]')`, "PDF card from persisted Hub reply", 10_000, errors);
  await page.evaluate(`document.querySelector('[title="large-multipage-report.pdf"] button').click()`);
  const canvasColor = (number, channel) => `(() => {
    const canvas = document.querySelector('canvas[aria-label="PDF 第 ${number} 页"]');
    if (!canvas) return false;
    const data = canvas.getContext('2d').getImageData(canvas.width / 2, canvas.height / 2, 1, 1).data;
    return data[${channel}] > 120 && data[${(channel + 1) % 3}] < 100 && data[${(channel + 2) % 3}] < 100;
  })()`;
  await waitUntil(page, canvasColor(1, 0), "First PDF page visibly rendered red from real Hub bytes", 20_000, errors);
  await page.evaluate(`[...document.querySelectorAll('[role="dialog"][aria-label="large-multipage-report.pdf"] button')].find(b => b.textContent === '下一页').click()`);
  await waitUntil(page, canvasColor(2, 1), "Second PDF page visibly rendered green", 20_000, errors);
  await page.evaluate(`[...document.querySelectorAll('[role="dialog"][aria-label="large-multipage-report.pdf"] button')].find(b => b.textContent === '下一页').click()`);
  await waitUntil(page, canvasColor(3, 2), "Last PDF page visibly rendered blue", 20_000, errors);
  if (expectedPdf) {
    const downloadDir = mkdtempSync(join(tmpdir(), "crossagents-pdf-download-"));
    try {
      await page.send("Browser.setDownloadBehavior", { behavior: "allow", downloadPath: downloadDir });
      await page.evaluate(`[...document.querySelectorAll('[role="dialog"][aria-label="large-multipage-report.pdf"] button')].find(b => b.textContent === '下载').click()`);
      const file = join(downloadDir, "large-multipage-report.pdf");
      for (let i = 0; i < 100 && (!existsSync(file) || statSync(file).size !== expectedPdf.length); i++) await sleep(100);
      assert.ok(readFileSync(file).equals(expectedPdf), "Downloaded browser PDF must contain the original bytes");
    } finally {
      await page.send("Browser.setDownloadBehavior", { behavior: "default" }).catch(() => {});
      rmSync(downloadDir, { recursive: true, force: true });
    }
  }
  await page.evaluate(`document.querySelector('button[aria-label="关闭预览"]').click()`);
  await page.evaluate(`document.querySelector('[title="corrupt-report.pdf"] button').click()`);
  await waitUntil(page, `!!document.querySelector('[role="dialog"][aria-label="corrupt-report.pdf"] [role="alert"]')`, "Corrupt PDF reports a renderer error instead of a blank preview", 10_000, errors);
  await page.evaluate(`document.querySelector('button[aria-label="关闭预览"]').click()`);
  console.log(`[PASS] Real-Hub Chrome PDF — every page rendered with expected pixels${expectedPdf ? " and downloaded original bytes" : ""}`);
}

export async function runTest3RealChromeDom(hub, initialInfo, agent) {
  seedMarkdownOverflow(hub, agent);
  const keyboardFixture = await createKeyboardScrollFixture(hub, agent.cwd);
  const uiSrv = await startGuiProxyServer(hub.port, hub.token);
  let workContext;
  try {
    const consoleErrors = [];
    const page = await launchCdpBrowser({
      width: 1280,
      height: 800,
      noSandbox,
      onConsoleError: (msg) => {
        consoleErrors.push(msg);
        console.error("[real-hub chrome console.error]", msg);
      },
    });

    try {
      await trackEventDocuments(page);
      // Capture uncaught page errors and unhandled promise rejections (NO mocks or bridge stubs).
      await page.send("Page.addScriptToEvaluateOnNewDocument", {
        source: `(() => {
          window.__REAL_HUB_PAGE_ERRORS__ = [];
          window.addEventListener("error", (ev) => {
            const msg = "PAGE_ERROR: " + ev.message + (ev.error?.stack ? " " + ev.error.stack : "");
            window.__REAL_HUB_PAGE_ERRORS__.push(msg);
            console.error(msg);
          });
          window.addEventListener("unhandledrejection", (ev) => {
            const msg = "UNHANDLED_REJECTION: " + String(ev.reason);
            window.__REAL_HUB_PAGE_ERRORS__.push(msg);
            console.error(msg);
          });
        })();`,
      });

      // Load #/settings/device directly from real built GUI + real Hub backend.
      await page.navigate(`${uiSrv.url}/#/settings/device`);
      await waitUntil(
        page,
        `(() => {
          const row = document.querySelector('[data-role="hub"]');
          const txt = row?.innerText || "";
          return txt.includes(${JSON.stringify(initialInfo.machine.hostname)}) && txt.includes("当前 Hub");
        })()`,
        "Real Hub row loaded on #/settings/device",
        15_000,
        consoleErrors,
      );
      const devicePage = await page.evaluate(`document.body.innerText`);
      assert.ok(devicePage.includes("连接的客户端"), "我的Hub should title the client list 连接的客户端");
      assert.ok(devicePage.includes(`共享 Hub（${initialInfo.machine.hostname}）`), "我的Hub should name the Hub in the sharing heading");
      await verifyHubSettingsLayout(page, consoleErrors);

      // Assert Settings nav renders exact 4 canonical pages under 连接与Hub, sits flush-left beside the sidebar,
      // and removes deleted Git / Notes / Hub pages & 收起分类 button.
      const settingsLayout = await page.evaluate(`(() => {
        const nav = document.querySelector('nav[aria-label="设置分类"]');
        const list = document.querySelector('.frame-list');
        const items = [...document.querySelectorAll('nav button, [class*="nav"] button')]
          .map((b) => b.textContent?.trim() || "")
          .filter((t) => ["我的连接", "我的Hub", "主机与连接", "当前主机与设备", "AI 服务与用量", "偏好与关于", "Git", "团队笔记", "Hub"].includes(t));
        const navRect = nav?.getBoundingClientRect();
        const listRect = list?.getBoundingClientRect();
        return {
          items,
          navText: nav?.innerText || "",
          gapPx: navRect && listRect ? Math.round(navRect.left - listRect.right) : null,
        };
      })()`);
      assert.deepEqual(
        settingsLayout.items,
        ["我的连接", "我的Hub", "AI 服务与用量", "偏好与关于"],
        `Expected exact 4 Settings pages, got ${JSON.stringify(settingsLayout.items)}`,
      );
      assert.ok(
        settingsLayout.navText.includes("连接与Hub"),
        `Expected Settings group label '连接与Hub', got: ${settingsLayout.navText}`,
      );
      assert.ok(
        settingsLayout.gapPx !== null && settingsLayout.gapPx >= -2 && settingsLayout.gapPx <= 24,
        `Settings nav must sit flush-left next to sidebar without dead gap, got gapPx=${settingsLayout.gapPx}`,
      );
      assertNoLegacyCopy(await page.evaluate("document.body.innerText"), "#/settings/device (initial)");

      // Click `改名` and submit "Real-Hub-Alpha" against the real Hub (`POST /v1/hub/name`).
      await page.evaluate(`(() => {
        const row = document.querySelector('[data-role="hub"]');
        const btn = [...row.querySelectorAll('button')].find((b) => b.textContent.trim() === '改名');
        if (!btn) throw new Error('Missing 改名 button on [data-role="hub"]');
        btn.click();
      })()`);
      await waitUntil(
        page,
        '!!document.querySelector(\'[data-role="hub"] input\')',
        "Hub rename input opened",
        10_000,
        consoleErrors,
      );
      assert.equal(await page.evaluate(`(() => {
        const row = document.querySelector('[data-role="hub"]');
        const tip = row.querySelector('button[aria-label="留空恢复默认机器名。"]');
        return row.querySelector("input").placeholder === "Hub 名称" && tip?.getAttribute("aria-expanded") === "false";
      })()`), true, "Hub rename explanation is available on demand");
      await page.evaluate(`(() => {
        const input = document.querySelector('[data-role="hub"] input');
        const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
        setter.call(input, 'Real-Hub-Alpha');
        input.dispatchEvent(new Event('input', { bubbles: true }));
      })()`);
      await sleep(50);
      await page.evaluate(`document.querySelector('[data-role="hub"] button[type="submit"]').click()`);
      await waitUntil(
        page,
        `(() => {
          const row = document.querySelector('[data-role="hub"]');
          return !row?.querySelector('input') && (row?.innerText || '').includes('Real-Hub-Alpha');
        })()`,
        "Rendered DOM on #/settings/device updated to Real-Hub-Alpha",
        15_000,
        consoleErrors,
      );

      // Assert real Hub HTTP API & persisted machine.json keep identical hub_id and reflect "Real-Hub-Alpha".
      const renamedInfoRes = await hubRequest(hub.port, "GET", "/v1/info", { token: hub.token });
      assert.equal(renamedInfoRes.status, 200);
      const renamedInfo = renamedInfoRes.json();
      assert.equal(renamedInfo.hub_id, initialInfo.hub_id, "hub_id must remain immutable across Hub rename");
      assert.equal(
        renamedInfo.machine?.hostname,
        "Real-Hub-Alpha",
        `Expected real GET /v1/info machine.hostname === 'Real-Hub-Alpha', got ${renamedInfoRes.text}`,
      );
      const persistedMachine = JSON.parse(readFileSync(join(hub.home, "machine.json"), "utf8"));
      assert.equal(persistedMachine.name, "Real-Hub-Alpha", "machine.json must persist Real-Hub-Alpha");
      assert.equal(persistedMachine.id, initialInfo.hub_id, "machine.json must persist immutable hub_id");

      // Verify live real-Hub SSE device.created -> self-rename device.updated -> device.revoked without reload,
      // AND assert authorized client rows do NOT render an admin "改名" button.
      const liveDevRes = await hubRequest(hub.port, "POST", "/v1/devices", {
        token: hub.token,
        body: { name: "Real-SSE-Phone", level: "read", os: "ios" },
      });
      assert.equal(liveDevRes.status, 200);
      const liveDev = liveDevRes.json();
      await waitUntil(
        page,
        'document.body.innerText.includes("Real-SSE-Phone")',
        "Real SSE device.created propagated to Chrome DOM",
        10_000,
        consoleErrors,
      );
      const devRowHasRename = await page.evaluate(`(() => {
        const rows = [...document.querySelectorAll('.device-row:not([data-role="hub"])')];
        return rows.some((r) => [...r.querySelectorAll('button')].some((b) => b.textContent.trim() === '改名'));
      })()`);
      assert.equal(devRowHasRename, false, "Authorized client rows must NOT render admin 改名 button");
      const timeTipSelector = 'button[aria-label="Real-SSE-Phone 时间信息"]';
      const clientStatus = await page.evaluate(`(() => {
        const tip = document.querySelector(${JSON.stringify(timeTipSelector)});
        const client = tip?.closest(".device-row");
        return { text: client?.innerText || "", expanded: tip?.getAttribute("aria-expanded") };
      })()`);
      assert.match(clientStatus.text, /离线|在线/, "Client retains its visible connection status");
      assert.doesNotMatch(clientStatus.text, /创建|最后在线/, "Client metadata should stay collapsed");
      assert.equal(clientStatus.expanded, "false");
      await page.evaluate(`(() => {
        document.querySelector(${JSON.stringify(timeTipSelector)}).scrollIntoView({ block: "center" });
        return new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve(true))));
      })()`);
      await page.evaluate(`document.querySelector(${JSON.stringify(timeTipSelector)}).click()`);
      await waitUntil(page, `[...document.querySelectorAll('[role="tooltip"]')].some(tip => tip.innerText.includes("创建于") && tip.innerText.includes("最后在线"))`,
        "Client timestamps available on demand", 5_000, consoleErrors);
      await page.evaluate(`document.querySelector(${JSON.stringify(timeTipSelector)}).click()`);

      const selfRenameRes = await hubRequest(hub.port, "POST", "/v1/devices/self/name", {
        token: liveDev.token,
        body: { name: "我的 iPhone Pro" },
      });
      assert.equal(selfRenameRes.status, 200);
      await waitUntil(
        page,
        'document.body.innerText.includes("我的 iPhone Pro")',
        "Real SSE device.updated from self-rename propagated to Chrome DOM",
        10_000,
        consoleErrors,
      );

      const liveRevokeRes = await hubRequest(
        hub.port,
        "DELETE",
        `/v1/devices/${encodeURIComponent(liveDev.device.id)}`,
        { token: hub.token },
      );
      assert.equal(liveRevokeRes.status, 200);
      await waitUntil(
        page,
        '!document.body.innerText.includes("我的 iPhone Pro")',
        "Real SSE device.revoked removed row from Chrome DOM",
        10_000,
        consoleErrors,
      );

      // Navigate across #/, #/s/<agent.id>, and all 4 canonical settings pages; verify zero legacy/deleted surfaces.
      for (const [hash, readyExpr] of [
        ["#/", '!!document.querySelector(".home-composer")'],
        [`#/s/${encodeURIComponent(agent.id)}`, '!!document.querySelector(".pane .composer") && !!document.querySelector(".ca-chat-head")'],
        ["#/settings/hosts", '!!document.querySelector(".settings-section")'],
        [
          "#/settings/device",
          'Boolean(document.querySelector(\'[data-role="hub"]\')?.innerText?.includes("Real-Hub-Alpha"))',
        ],
        ["#/settings/services", '!!document.querySelector(".services-page")'],
        ["#/settings/preferences", 'document.body.innerText.includes("关于")'],
      ]) {
        await page.evaluate(`location.hash = ${JSON.stringify(hash)}`);
        await waitUntil(page, readyExpr, `wide page ${hash} ready`, 15_000, consoleErrors);
        const bodyText = await page.evaluate("document.body.innerText");
        assertNoLegacyCopy(bodyText, `wide ${hash}`);
        if (hash.startsWith("#/s/")) {
          for (const bannedUi of ["自定义规则", "改动与文件", "名片"]) {
            assert.equal(bodyText.includes(bannedUi), false, `[wide ${hash}] Deleted UI '${bannedUi}' must not appear`);
          }
          const leakedNarrowBack = await page.evaluate(`(() => {
            return [...document.querySelectorAll('.ca-only-narrow')].some((el) => getComputedStyle(el).display !== 'none');
          })()`);
          assert.equal(leakedNarrowBack, false, `[wide ${hash}] Mobile-only back arrow (.ca-only-narrow) must stay hidden on wide desktop`);
          const redundantAuthor = await page.evaluate(`document.querySelectorAll('.ca-chat-by').length`);
          assert.equal(redundantAuthor, 0, `[wide ${hash}] Redundant per-reply avatar/name header (.ca-chat-by) must not appear`);

          await verifyMarkdownCodeOverflow(page, consoleErrors);
          await verifySessionUxAndFloatingViewer(page, consoleErrors);
          await verifyCommandLogChrome(page, consoleErrors);
          await verifyPdfChrome(page, consoleErrors, readFileSync(join(agent.cwd, "large-multipage-report.pdf")));
          const previousDocument = await eventDocument(page);
          const previous = await waitForEventWire(uiSrv, () => activeDocumentStream(uiSrv, previousDocument), "Original document has one live SSE connection before full navigation");
          await page.navigate(`${uiSrv.url}/?command-log-recovery=1${hash}`);
          const currentDocument = await eventDocument(page);
          assert.notEqual(currentDocument, previousDocument, "Command-log recovery must load a new document");
          const current = await waitForEventWire(uiSrv, () => activeDocumentStream(uiSrv, currentDocument), "Recovery document has one live SSE connection");
          console.log(`[Real-Hub SSE navigation] Previous document ${previousDocument} stream #${previous.id} ${previous.state}; current document ${currentDocument} stream #${current.id} ${current.state}`);
          await waitForEventWire(uiSrv, () => previous.state === "closed" && uiSrv.eventStreams.every(stream => stream.documentId !== previousDocument || stream.state === "closed") && activeDocumentStream(uiSrv, currentDocument), "Full navigation closes every old-document SSE connection without interrupting the current document");
          assert.equal(activeDocumentStream(uiSrv, currentDocument), current, "Recovery uses its original SSE connection");
          await verifyCommandLogChrome(page, consoleErrors);

          // Verify Cursor-style folder '+' quick new-chat button opens #/new scoped to agent-ws.
          const folderNewBtn = await page.evaluate(`(() => {
            const btn = document.querySelector('button[aria-label="在 agent-ws 中新建会话"]');
            if (!btn) return false;
            btn.click();
            return true;
          })()`);
          assert.equal(folderNewBtn, true, "Expected Cursor-style '+' button on agent-ws project folder");
          await waitUntil(
            page,
            `location.hash === "#/new" && !!document.querySelector(".home-composer") && document.querySelector('.home-composer button[aria-label="会话设置"]')?.title.includes("agent-ws")`,
            "Clicking folder '+' opened #/new pre-selected to agent-ws",
            10_000,
            consoleErrors,
          );
        }
        if (hash === "#/settings/preferences") {
          const fontCheck = await page.evaluate(`(() => {
            const basePx = parseFloat(getComputedStyle(document.body).fontSize);
            const group = document.querySelector('[aria-label="字体大小"]');
            if (!group) return { ok: false, reason: "missing 字体大小 radiogroup" };
            const lgBtn = [...group.querySelectorAll('button')].find((b) => b.textContent?.trim() === '大');
            const mdBtn = [...group.querySelectorAll('button')].find((b) => b.textContent?.trim() === '标准');
            if (!lgBtn || !mdBtn) return { ok: false, reason: "missing 大/标准 buttons" };
            lgBtn.click();
            const lgDataset = document.documentElement.dataset.fontSize;
            const lgPx = parseFloat(getComputedStyle(document.body).fontSize);
            mdBtn.click();
            const mdDataset = document.documentElement.dataset.fontSize;
            return { ok: true, basePx, lgDataset, lgPx, mdDataset };
          })()`);
          assert.equal(fontCheck.ok, true, `Font size control check failed: ${JSON.stringify(fontCheck)}`);
          assert.equal(fontCheck.lgDataset, "lg");
          assert.ok(fontCheck.lgPx > fontCheck.basePx + 1, `Expected lg font size (${fontCheck.lgPx}) > base (${fontCheck.basePx})`);
          assert.equal(fontCheck.mdDataset, "md");
        }
      }

      await verifyKeyboardScroll(page, hub, keyboardFixture, false, consoleErrors);
      workContext = await createWorkContext(hub);
      await verifyConversationActivity(page, workContext, agent, uiSrv, consoleErrors);
      await verifyWorkContext(page, workContext, agent, false, consoleErrors);
      const pageErrors = await page.evaluate("window.__REAL_HUB_PAGE_ERRORS__ || []");
      assert.deepEqual(pageErrors, [], `Unexpected uncaught page errors: ${pageErrors.join(" | ")}`);
      assert.equal(
        consoleErrors.some((msg) => msg.includes("Maximum update depth exceeded")),
        false,
        `React infinite-loop error detected: ${consoleErrors.join(" | ")}`,
      );
      assert.deepEqual(
        consoleErrors,
        [],
        `Unexpected Chrome console errors: ${consoleErrors.join(" | ")}`,
      );

      console.log(
        '[PASS] Real-Hub Test 3 — Wide 1280x800 Chrome DOM: 4 Settings pages, immutable hub_id rename, live self-rename SSE, clean session, zero console errors',
      );
    } finally {
      await page.close();
    }

    // Test 4 — Real Mobile Narrow (390x844) Chrome DOM against REAL Hub
    const mobileErrors = [];
    const phone = await launchCdpBrowser({
      width: 390,
      height: 844,
      mobile: true,
      noSandbox,
      onConsoleError: (msg) => {
        mobileErrors.push(msg);
        console.error("[real-hub mobile console.error]", msg);
      },
    });
    try {
      await phone.send("Page.addScriptToEvaluateOnNewDocument", {
        source: `(() => {
          window.__REAL_HUB_MOBILE_ERRORS__ = [];
          window.addEventListener("error", (ev) => window.__REAL_HUB_MOBILE_ERRORS__.push(ev.message));
          window.addEventListener("unhandledrejection", (ev) => window.__REAL_HUB_MOBILE_ERRORS__.push(String(ev.reason)));
        })();`,
      });
      await phone.send("Page.addScriptToEvaluateOnNewDocument", { source: keyboardScrollReplayHook });
      await phone.send("Emulation.setDeviceMetricsOverride", {
        width: 390, height: 844, deviceScaleFactor: 1, mobile: true,
        screenWidth: 390, screenHeight: 844, screenOrientation: { type: "portraitPrimary", angle: 0 },
      });
      await phone.navigate(`${uiSrv.url}/#/s/${encodeURIComponent(agent.id)}`);
      for (const [hash, readyExpr] of [
        [`#/s/${encodeURIComponent(agent.id)}`, '!!document.querySelector(".pane .composer") && !!document.querySelector(".ca-chat-head")'],
        ["#/new", '!!document.querySelector(".home-composer")'],
        ["#/settings/hosts", '!!document.querySelector(".settings-section")'],
        ["#/settings/device", 'Boolean(document.querySelector(\'[data-role="hub"]\')?.innerText?.includes("Real-Hub-Alpha"))'],
        ["#/settings/services", '!!document.querySelector(".services-page")'],
        ["#/settings/preferences", 'document.body.innerText.includes("关于")'],
      ]) {
        await phone.evaluate(`location.hash = ${JSON.stringify(hash)}`);
        await waitUntil(phone, readyExpr, `mobile 390px page ${hash} ready`, 15_000, mobileErrors);
        const check = await phone.evaluate(`({
          inner: window.innerWidth,
          doc: document.documentElement.scrollWidth,
          body: document.body.scrollWidth,
          text: document.body.innerText,
        })`);
        assert.ok(
          check.doc <= check.inner && check.body <= check.inner,
          `[mobile 390px ${hash}] horizontal overflow: doc=${check.doc}, body=${check.body}, inner=${check.inner}`,
        );
        assertNoLegacyCopy(check.text, `mobile 390px ${hash}`);
        if (hash === "#/settings/device") {
          assert.ok(check.text.includes("连接的客户端"), "Mobile My Hub includes the client list title");
          assert.ok(check.text.includes("共享 Hub（Real-Hub-Alpha）"), "Mobile sharing title names the current Hub");
          await verifyHubSettingsLayout(phone, mobileErrors);
          await phone.send("Emulation.setDeviceMetricsOverride", { width: 320, height: 844, deviceScaleFactor: 1, mobile: true, screenWidth: 390, screenHeight: 844, screenOrientation: { type: "portraitPrimary", angle: 0 } });
          try {
            await waitUntil(phone, "innerWidth === 320", "320px compact settings viewport", 5_000, mobileErrors);
            await verifyHubSettingsLayout(phone, mobileErrors, true);
          } finally {
            await phone.send("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 1, mobile: true, screenWidth: 390, screenHeight: 844, screenOrientation: { type: "portraitPrimary", angle: 0 } });
            await waitUntil(phone, "innerWidth === 390", "390px settings viewport restored", 5_000, mobileErrors);
          }
        }
        if (hash === "#/new") {
          const setupSelector = '.home-composer button[aria-label="会话设置"]';
          await waitUntil(phone, `document.querySelector(${JSON.stringify(setupSelector)})?.getAttribute("aria-expanded") === "false"`,
            "Fresh solo composer starts with setup collapsed", 5_000, mobileErrors);
          await verifyMobileComposerLayout(phone, mobileErrors, ".home-composer");
          await phone.send("Emulation.setDeviceMetricsOverride", { width: 320, height: 844, deviceScaleFactor: 1, mobile: true, screenWidth: 390, screenHeight: 844, screenOrientation: { type: "portraitPrimary", angle: 0 } });
          try {
            await waitUntil(phone, "innerWidth === 320", "320px compact composer viewport", 5_000, mobileErrors);
            await verifyMobileComposerLayout(phone, mobileErrors, ".home-composer");
          } finally {
            await phone.send("Emulation.setDeviceMetricsOverride", { width: 390, height: 844, deviceScaleFactor: 1, mobile: true, screenWidth: 390, screenHeight: 844, screenOrientation: { type: "portraitPrimary", angle: 0 } });
            await waitUntil(phone, "innerWidth === 390", "390px composer viewport restored", 5_000, mobileErrors);
          }
          await phone.evaluate(`document.querySelector(${JSON.stringify(setupSelector)}).click()`);
          await waitUntil(phone, `document.querySelector('.home-composer button[aria-expanded="true"]') && [...document.querySelectorAll("button[aria-pressed]")].some(button => button.textContent === "团队" && button.getAttribute("aria-pressed") === "false")`,
            "Solo setup exposes an explicit team switch", 5_000, mobileErrors);
          await phone.evaluate(`[...document.querySelectorAll("button[aria-pressed]")].find(button => button.textContent === "团队").click()`);
          await waitUntil(phone, `!!document.querySelector('.home-composer button.send[aria-label="开始"]')`,
            "Explicit team mode changes the primary action to start", 5_000, mobileErrors);
          await phone.evaluate(`[...document.querySelectorAll("button[aria-pressed]")].find(button => button.textContent === "团队").click()`);
          await waitUntil(phone, `!!document.querySelector('.home-composer button.send[aria-label="发送"]')`,
            "Returning to solo mode restores the send action", 5_000, mobileErrors);
          await phone.evaluate(`document.querySelector(${JSON.stringify(setupSelector)}).click()`);
        }
        if (hash.startsWith("#/s/")) {
          await verifyMobileComposerLayout(phone, mobileErrors, ".pane .composer");
          await verifyMarkdownCodeOverflow(phone, mobileErrors, true);
          await verifyCommandLogChrome(phone, mobileErrors);
          await verifyPdfChrome(phone, mobileErrors, readFileSync(join(agent.cwd, "large-multipage-report.pdf")));
          assert.equal(await phone.evaluate("document.documentElement.scrollWidth > innerWidth"), false);
          for (const bannedUi of ["自定义规则", "改动与文件", "名片"]) {
            assert.equal(check.text.includes(bannedUi), false, `[mobile 390px ${hash}] Deleted UI '${bannedUi}' must not appear`);
          }
        }
      }
      await verifyKeyboardScroll(phone, hub, keyboardFixture, true, mobileErrors);
      await verifyWorkContext(phone, workContext, agent, true, mobileErrors);
      const uncaught = await phone.evaluate("window.__REAL_HUB_MOBILE_ERRORS__ || []");
      assert.deepEqual(uncaught, [], `Unexpected mobile uncaught errors: ${uncaught.join(" | ")}`);
      assert.deepEqual(mobileErrors, [], `Unexpected mobile console errors: ${mobileErrors.join(" | ")}`);
      console.log(
        "[PASS] Real-Hub Test 4 — Narrow mobile Chrome DOM: new chat, session & all 4 Settings pages have zero overflow, zero deleted UI, zero errors",
      );
    } finally {
      await phone.close();
    }
  } finally {
    await uiSrv.close();
  }
}

/**
 * Test 5 — Verifies API version mismatch renders an explicit recovery UI instead of hanging on "加载中…".
 */
export async function verifyApiVersionMismatchRecovery(url) {
  const consoleErrors = [];
  const page = await launchCdpBrowser({
    width: 1024,
    height: 700,
    noSandbox,
    onConsoleError: (msg) => consoleErrors.push(msg),
  });
  try {
    await page.navigate(`${url}/#/`);
    await waitUntil(
      page,
      'document.body.innerText.includes("Hub 与客户端版本不匹配")',
      "API version mismatch screen displayed instead of hanging on 加载中…",
      15_000,
      consoleErrors,
    );
    const body = await page.evaluate("document.body.innerText");
    assert.ok(body.includes("v999"), `Expected mismatch UI to display server API version v999, got:\n${body}`);
    assert.equal(body.includes("加载中"), false, `Mismatch UI must not stay stuck on 加载中, got:\n${body}`);
    console.log("[PASS] Real-Hub Test 5 — API version mismatch renders recovery UI (never stuck on 加载中…)");
  } finally {
    await page.close();
  }
}
