import assert from "node:assert/strict";
import { waitUntil } from "./harness.mjs";

/** The phone's composer stays one row through focus and short input, then grows with wrapped text. */
export async function verifyMobileComposerLayout(page, errors, composerSelector) {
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
      const controls = [...composer.querySelectorAll("button")].map(button => button.getBoundingClientRect())
        .filter(box => box.width > 0 && box.height > 0);
      const rowHeight = Math.max(textBox.height, ...controls.map(box => box.height));
      const contains = box => box.top >= card.top - 1 && box.bottom <= card.bottom + 1 &&
        box.left >= card.left - 1 && box.right <= card.right + 1 && box.width > 0 && box.height > 0;
      return {
        value: input.value,
        focused: document.activeElement === input,
        composerHeight: card.height,
        inputHeight: textBox.height,
        inputWidth: textBox.width,
        rowHeight,
        verticalInsets,
        centerDelta: Math.abs((textBox.top + textBox.bottom - sendBox.top - sendBox.bottom) / 2),
        sendOnRight: sendBox.left >= textBox.right - 1,
        contained: contains(textBox) && contains(sendBox),
        controlsSameRow: controls.every(box => contains(box) &&
          Math.abs((box.top + box.bottom - sendBox.top - sendBox.bottom) / 2) <= 4),
        lineHeight: parseFloat(getComputedStyle(input).lineHeight),
      };
    })()`);
  }

  function assertSingleRow(state, label) {
    const context = `${label}: ${JSON.stringify(state)}`;
    assert.ok(state.contained && state.controlsSameRow && state.sendOnRight && state.centerDelta <= 4 && state.inputWidth >= 80, context);
    assert.ok(state.composerHeight <= state.rowHeight + state.verticalInsets + 2, context);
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
  assert.equal(empty.value, "", "Expected a fresh composer draft");
  assertSingleRow(empty, "Empty phone composer");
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

    const long = await typeText("Long mobile composer text with several wrapped words. ".repeat(7).trim());
    assert.ok(long.contained && long.inputHeight >= short.inputHeight + short.lineHeight - 2 &&
      long.composerHeight >= short.composerHeight + short.lineHeight - 2, JSON.stringify({ short, long }));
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
  console.log("[PASS] Real-Hub mobile composer — empty, focus, short text and cleared draft stay one row; long text grows");
}
