import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { waitUntil } from "./harness.mjs";

/** Save a real viewport before asserting its geometry so a failure can be inspected. */
async function captureViewport(page, filename) {
  if (!filename) return;
  await page.evaluate("document.fonts.ready.then(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))))");
  writeFileSync(filename, await page.screenshot());
}

async function verifyComposerLayout(page, errors, composerSelector, screenshot) {
  const inputSelector = `${composerSelector} textarea`;
  const sendSelector = `${composerSelector} button.send`;
  await waitUntil(page, `!!document.querySelector(${JSON.stringify(inputSelector)}) && !!document.querySelector(${JSON.stringify(sendSelector)})`,
    "Mobile composer and send control rendered", 10_000, errors);

  async function measure() {
    await page.evaluate("new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve(true))))");
    return page.evaluate(`(() => {
      const input = document.querySelector(${JSON.stringify(inputSelector)});
      const send = document.querySelector(${JSON.stringify(sendSelector)});
      const composer = input.closest(".composer");
      const card = composer.getBoundingClientRect();
      const textBox = input.getBoundingClientRect();
      const sendBox = send.getBoundingClientRect();
      const cs = getComputedStyle(composer);
      const verticalInsets = [cs.paddingTop, cs.paddingBottom, cs.borderTopWidth, cs.borderBottomWidth]
        .reduce((sum, value) => sum + parseFloat(value), 0);
      const inputStyle = getComputedStyle(input);
      const canvas = document.createElement("canvas").getContext("2d");
      canvas.font = inputStyle.fontSize + " " + inputStyle.fontFamily;
      const controls = [...composer.querySelectorAll("button")].map(button => button.getBoundingClientRect())
        .filter(box => box.width > 0 && box.height > 0);
      const model = composer.querySelector(".chip-model > button");
      const modelBox = model?.getBoundingClientRect();
      const modelIcon = model?.querySelector(":scope > .vendor-mark")?.getBoundingClientRect();
      const modelLabel = model?.querySelector(".chip-label")?.getBoundingClientRect();
      const modelChevron = model?.querySelector(":scope > svg:last-child")?.getBoundingClientRect();
      const rowHeight = Math.max(textBox.height, ...controls.map(box => box.height));
      const contains = box => box.top >= card.top - 1 && box.bottom <= card.bottom + 1 &&
        box.left >= card.left - 1 && box.right <= card.right + 1 && box.width > 0 && box.height > 0;
      return {
        value: input.value,
        primaryLabel: send.getAttribute("aria-label"),
        focused: document.activeElement === input,
        composerHeight: card.height,
        composerWidth: card.width,
        parentWidth: composer.parentElement.clientWidth,
        centerOffset: Math.abs(card.left + card.width / 2 - (composer.parentElement.getBoundingClientRect().left + composer.parentElement.clientWidth / 2)),
        viewportWidth: innerWidth,
        documentWidth: document.documentElement.scrollWidth,
        minHit: parseFloat(cs.getPropertyValue("--hit")),
        smallestHit: Math.min(...controls.flatMap(box => [box.width, box.height])),
        font: document.documentElement.dataset.fontSize,
        model: modelBox && {
          width: modelBox.width,
          iconWidth: modelIcon?.width ?? 0,
          iconCenterDelta: modelIcon && Math.abs((modelIcon.left + modelIcon.right - modelBox.left - modelBox.right) / 2),
          labelWidth: modelLabel?.width ?? 0,
          chevronWidth: modelChevron?.width ?? 0,
        },
        placeholderWidth: canvas.measureText(input.placeholder).width,
        textAreaWidth: input.clientWidth - parseFloat(inputStyle.paddingLeft) - parseFloat(inputStyle.paddingRight),
        inputHeight: textBox.height,
        inputWidth: textBox.width,
        rowHeight,
        verticalInsets,
        centerDelta: Math.abs((textBox.top + textBox.bottom - sendBox.top - sendBox.bottom) / 2),
        sendOnRight: sendBox.left >= textBox.right - 1,
        contained: contains(textBox) && contains(sendBox),
        controlsSameRow: controls.every(box => contains(box) &&
          Math.abs((box.top + box.bottom - sendBox.top - sendBox.bottom) / 2) <= 4),
        lineHeight: parseFloat(inputStyle.lineHeight),
      };
    })()`);
  }

  function assertSingleRow(state, label) {
    const context = `${label}: ${JSON.stringify(state)}`;
    assert.ok(state.contained && state.controlsSameRow && state.sendOnRight && state.centerDelta <= 4 && state.inputWidth >= 80, context);
    assert.ok(state.composerHeight <= state.rowHeight + state.verticalInsets + 2, context);
    assert.ok(state.composerHeight <= state.minHit + 12 && state.smallestHit >= state.minHit - 1, context);
    assert.ok(state.composerWidth <= 561 && state.composerWidth <= state.parentWidth + 1, context);
    assert.ok(state.centerOffset <= 2 && state.documentWidth <= state.viewportWidth, context);
    assert.ok(state.placeholderWidth <= state.textAreaWidth + 1, context);
    if (composerSelector === ".pane .composer") assert.ok(state.model, `Session model picker missing: ${context}`);
    if (state.model && state.composerWidth <= 390) {
      const model = state.model;
      assert.ok(Math.abs(model.width - state.minHit) <= 1 && model.iconWidth >= 12 && model.iconCenterDelta <= 1, context);
      assert.ok(model.labelWidth <= 1 && model.chevronWidth <= 1, `Narrow composer should show only the model icon: ${context}`);
    }
    if (state.model && state.composerWidth >= 530 && state.font === "md") {
      assert.ok(state.model.labelWidth > 0 && state.model.chevronWidth > 0, `Spacious composer should show model details: ${context}`);
    }
  }

  async function typeText(text) {
    await page.evaluate(`document.querySelector(${JSON.stringify(inputSelector)}).select()`);
    await page.send("Input.insertText", { text });
    await waitUntil(page, `document.querySelector(${JSON.stringify(inputSelector)}).value === ${JSON.stringify(text)}`,
      "Mobile composer input updated", 5_000, errors);
    return measure();
  }

  await page.evaluate(`document.querySelector(${JSON.stringify(inputSelector)}).blur()`);
  const empty = await measure();
  await captureViewport(page, screenshot);
  assert.equal(empty.value, "", "Expected a fresh composer draft");
  assertSingleRow(empty, "Empty phone composer");
  if (composerSelector === ".pane .composer" && empty.composerWidth >= 530 && empty.font === "md" && empty.viewportWidth >= 720) {
    // A split pane can squeeze the input even while the shell remains wide.
    const cardSelector = JSON.stringify(composerSelector);
    const prior = await page.evaluate(`(() => {
      const card = document.querySelector(${cardSelector});
      const previous = card.style.maxWidth;
      card.style.maxWidth = "390px";
      return previous;
    })()`);
    try {
      const squeezed = await measure();
      assert.ok(squeezed.composerWidth <= 390 && squeezed.viewportWidth === empty.viewportWidth);
      assertSingleRow(squeezed, "Narrow composer in a wide shell");
    } finally {
      await page.evaluate(`document.querySelector(${cardSelector}).style.maxWidth = ${JSON.stringify(prior)}`);
    }
    assertSingleRow(await measure(), "Restored wide composer");
  }
  try {
    await page.evaluate(`document.querySelector(${JSON.stringify(inputSelector)}).focus()`);
    const focused = await measure();
    assert.ok(focused.focused, "Mobile textarea received focus");
    assertSingleRow(focused, "Focused empty phone composer");
    assert.ok(Math.abs(focused.composerHeight - empty.composerHeight) <= 2, JSON.stringify({ empty, focused }));

    const short = await typeText("hi");
    assert.ok(short.focused, "Short text remains in the focused mobile textarea");
    assertSingleRow(short, "Short phone input");
    assert.ok(Math.abs(short.composerHeight - empty.composerHeight) <= 2, JSON.stringify({ empty, short }));
    if (empty.primaryLabel === "停止回复") assert.equal(short.primaryLabel, "发送", "A draft replaces the stop action with send in the same row");

    const long = await typeText("Long mobile composer text with several wrapped words. ".repeat(7).trim());
    assert.ok(long.contained && long.inputHeight >= short.inputHeight + short.lineHeight - 2 &&
      long.composerHeight >= short.composerHeight + short.lineHeight - 2 && long.composerWidth === short.composerWidth,
      JSON.stringify({ short, long }));
    const explicit = await typeText("one\ntwo\nthree");
    assert.ok(explicit.inputHeight >= short.inputHeight + 2 * short.lineHeight - 2 && explicit.contained, JSON.stringify({ short, explicit }));
  } finally {
    // Leave the draft empty before returning to the caller.
    await page.evaluate(`(() => {
      const input = document.querySelector(${JSON.stringify(inputSelector)});
      const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value").set;
      setter.call(input, "");
      input.dispatchEvent(new Event("input", { bubbles: true }));
      input.blur();
    })()`);
  }
  const cleared = await measure();
  assert.equal(cleared.value, "");
  assertSingleRow(cleared, "Cleared phone composer");
  assert.ok(Math.abs(cleared.composerHeight - empty.composerHeight) <= 2, JSON.stringify({ empty, cleared }));
  assert.equal(cleared.primaryLabel, empty.primaryLabel, "Clearing the draft restores its original primary action");
  // Allow the production debounced draft persistence to remove the last nonempty value.
  await waitUntil(page, `(() => {
    const base = ${JSON.stringify(composerSelector === ".home-composer" ? "crossagents.draft.home" : "crossagents.draft.session.")};
    const key = base.endsWith(".") ? base + location.hash.split("/")[2] : base;
    return !Object.keys(localStorage).some(k => k === key || k.startsWith(key + "@"));
  })()`, "Cleared draft persisted before navigation", 5_000, errors);
  console.log("[PASS] Real-Hub composer — empty, focus, short text and cleared draft stay one row; long text grows");
}

const setup = 'document.querySelector(\'.home-composer button[aria-label="会话设置"]\')';
const panel = `document.getElementById(${setup}.getAttribute("aria-controls"))`;
const primary = 'document.querySelector(".home-composer button.send")';
const panelButton = name => `[...(${panel}?.querySelectorAll("button") ?? [])].find(b => b.textContent.trim() === ${JSON.stringify(name)})`;
const menuItem = name => `[...document.querySelectorAll(".menu-item")].find(b => b.querySelector(".menu-label")?.textContent.trim() === ${JSON.stringify(name)})`;
const advanced = 'document.querySelector(\'[aria-label="团队选项"]\')';

async function click(page, expression, errors, label) {
  await waitUntil(page, `Boolean(${expression})`, label, 5_000, errors);
  await page.evaluate(`(${expression}).click()`);
}

async function verifyHomeModes(page, errors, screenshot) {
  const expect = (expression, label) => waitUntil(page, expression, label, 5_000, errors);
  const toggle = () => click(page, setup, errors, "Open or close mode and workspace setup");
  const opened = () => expect(`${setup}.getAttribute("aria-expanded") === "true" && !!${panel}`, "Setup is expanded");
  const closed = () => expect(`${setup}.getAttribute("aria-expanded") === "false" && !${advanced}`, "Setup and its advanced options are collapsed");
  const initialTitle = await page.evaluate(`${setup}.title`);
  await toggle();
  await opened();
  if (await page.evaluate(`${panelButton("团队")}?.getAttribute("aria-pressed") === "true"`)) {
    await click(page, panelButton("团队"), errors, "Switch to solo");
  }
  if (!await page.evaluate(`Boolean(${panelButton("不选项目")})`)) {
    await click(page, `${panel}.querySelector(".chip-menu > button")`, errors, "Open the current workspace menu");
    await click(page, menuItem("不选项目"), errors, "Clear the currently selected workspace");
  }
  await expect(`Boolean(${panelButton("不选项目")})`, "Solo can have no project");
  await expect(`${panelButton("团队")}?.getAttribute("aria-pressed") === "false"`, "Solo setup exposes an explicit team switch");
  await click(page, panelButton("团队"), errors, "Switch to team");
  await expect(`${setup}.dataset.mode === "team" && ${setup}.dataset.workspaceRequired === "true" && ${primary}.getAttribute("aria-label") === "开始"`,
    "Team mode signals the missing workspace on its compact control");
  await toggle();
  await closed();
  await verifyComposerLayout(page, errors, ".home-composer");

  await page.evaluate('document.querySelector(".home-composer textarea").focus()');
  await page.send("Input.insertText", { text: "team request" });
  await expect(`document.querySelector(".home-composer textarea").value === "team request" && ${primary}.disabled`, "Team cannot start without a workspace");

  await toggle();
  await opened();
  await click(page, panelButton("选工作区"), errors, "Open required workspace menu");
  await click(page, menuItem("agent-ws"), errors, "Select the real Hub project fixture");
  await expect(`${setup}.title.includes("agent-ws") && !${setup}.hasAttribute("data-workspace-required")`, "Team workspace is selected");
  await expect(`document.querySelector(".home-composer textarea").value === "team request" &&
    ${primary}.disabled === !document.querySelector(".home-composer .chip-model")`, "Workspace selection preserves the request and restores readiness when a model is available");
  await page.evaluate('(() => { const el = document.querySelector(".home-composer textarea"); Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value").set.call(el, ""); el.dispatchEvent(new Event("input", { bubbles: true })); el.blur(); })()');
  await click(page, panelButton("选项"), errors, "Open advanced team options");
  await expect(`!!${advanced}`, "Advanced team permissions and roster are visible");
  await captureViewport(page, screenshot);
  assert.ok(await page.evaluate(`(() => { const p = ${panel}; return p.scrollWidth <= p.clientWidth + 1 && document.documentElement.scrollWidth <= innerWidth; })()`),
    "Expanded setup fits the real viewport");
  await click(page, panelButton("选项"), errors, "Close advanced team options");
  await expect(`!${advanced}`, "Advanced options close independently");
  await click(page, panelButton("选项"), errors, "Reopen advanced team options");
  await toggle();
  await closed();
  await verifyComposerLayout(page, errors, ".home-composer");

  await toggle();
  await opened();
  assert.equal(await page.evaluate(`!!${advanced}`), false, "Advanced settings stay collapsed on reopen");
  await click(page, panelButton("团队"), errors, "Return to solo");
  await expect(`${setup}.dataset.mode === "solo" && ${primary}.getAttribute("aria-label") === "发送"`, "Solo action restored");
  if (initialTitle.includes("不选项目")) {
    await click(page, panelButton("agent-ws"), errors, "Restore original workspace scope");
    await click(page, menuItem("不选项目"), errors, "Restore no-project scope");
  }
  await toggle();
  await closed();
  console.log("[PASS] Real-Hub Home — team with or without a workspace, advanced settings and solo mode");
}

/** Exercise the same surface at desktop, narrow phone, landscape and increased system text size. */
export async function verifyComposerAtViewports(page, fixtureId, mobile, errors, visualDir) {
  const original = await page.evaluate("({ width: innerWidth, height: innerHeight, font: document.documentElement.dataset.fontSize })");
  const states = mobile ? [
    { width: 390, height: 844, mobile: true, screenWidth: 390, screenHeight: 844, screenOrientation: { type: "portraitPrimary", angle: 0 }, font: "md" },
    { width: 320, height: 844, mobile: true, screenWidth: 390, screenHeight: 844, screenOrientation: { type: "portraitPrimary", angle: 0 }, font: "md" },
    { width: 320, height: 844, mobile: true, screenWidth: 390, screenHeight: 844, screenOrientation: { type: "portraitPrimary", angle: 0 }, font: "xl" },
    { width: 844, height: 390, mobile: true, screenWidth: 844, screenHeight: 390, screenOrientation: { type: "landscapePrimary", angle: 90 }, font: "xl" },
  ] : [
    { width: 1280, height: 800, mobile: false, font: "md" },
    { width: 1280, height: 800, mobile: false, font: "xl" },
  ];
  if (visualDir) mkdirSync(visualDir, { recursive: true });
  try {
    for (const { font, ...state } of states) {
      // One screenshot per surface at each distinct viewport. Keep both font sizes under assertion.
      const visual = visualDir && (state.width === 1280 || state.width === 390 ? font === "md" : font === "xl");
      const screenshot = surface => visual ? join(visualDir, `${state.width}x${state.height}-${font}-${surface}.png`) : undefined;
      await page.send("Emulation.setDeviceMetricsOverride", { ...state, deviceScaleFactor: 1 });
      await waitUntil(page, `innerWidth === ${state.width} && innerHeight === ${state.height}`, "Composer viewport resized", 5_000, errors);
      await page.evaluate(`document.documentElement.dataset.fontSize = ${JSON.stringify(font)}`);
      await page.evaluate('location.hash = "#/new"');
      await waitUntil(page, '!!document.querySelector(".home-composer")', "New composer ready at this viewport", 5_000, errors);
      await waitUntil(page, `${setup}?.getAttribute("aria-expanded") === "false"`, "Fresh solo composer starts with setup collapsed", 5_000, errors);
      await verifyComposerLayout(page, errors, ".home-composer", screenshot("new"));
      await verifyHomeModes(page, errors, screenshot("team-settings"));
      await page.evaluate(`location.hash = ${JSON.stringify("#/s/" + fixtureId)}`);
      await waitUntil(page, '!!document.querySelector(".pane .composer")', "Session composer ready at this viewport", 10_000, errors);
      await verifyComposerLayout(page, errors, ".pane .composer", screenshot("session"));
      console.log(`[PASS] Real-Hub composer viewport — ${state.width}x${state.height}, ${font}`);
    }
  } finally {
    const restoreFont = original.font === undefined ? "delete document.documentElement.dataset.fontSize" : `document.documentElement.dataset.fontSize = ${JSON.stringify(original.font)}`;
    await page.evaluate(restoreFont);
    await page.send("Emulation.setDeviceMetricsOverride", {
      width: original.width, height: original.height, mobile, deviceScaleFactor: 1,
      ...(mobile ? { screenWidth: 390, screenHeight: 844, screenOrientation: { type: "portraitPrimary", angle: 0 } } : {}),
    });
    await waitUntil(page, `innerWidth === ${original.width} && innerHeight === ${original.height}`, "Original composer viewport restored", 5_000, errors);
  }
}
