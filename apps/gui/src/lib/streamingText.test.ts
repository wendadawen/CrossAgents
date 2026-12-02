import assert from "node:assert/strict";
import { test } from "node:test";
import { advanceStreamLength } from "./streamingText.ts";

test("advanceStreamLength snaps immediately when not streaming or backlog is zero", () => {
  assert.equal(advanceStreamLength("hello world", 3, 16, false), 11);
  assert.equal(advanceStreamLength("hello", 5, 16, true), 5);
  assert.equal(advanceStreamLength("hi", 10, 16, true), 2);
});

test("advanceStreamLength smoothly paces bursts and accelerates for large backlogs", () => {
  const burst = "这是一段一次性推过来的比较长的中文回复，测试平滑吐字节奏。";
  const step1 = advanceStreamLength(burst, 0, 16.67, true);
  assert.ok(step1 > 0 && step1 < burst.length, `expected partial step, got ${step1}/${burst.length}`);

  const huge = "a".repeat(600);
  const bigStep = advanceStreamLength(huge, 0, 16.67, true);
  assert.ok(bigStep >= 80, `expected proportional catch-up for huge burst, got ${bigStep}`);
});

test("advanceStreamLength never splits UTF-16 surrogate pairs (emoji)", () => {
  const emojiText = "🚀🔥✨🎉";
  let shown = 0;
  while (shown < emojiText.length) {
    shown = advanceStreamLength(emojiText, shown, 16.67, true);
    const slice = emojiText.slice(0, shown);
    const lastCode = slice.charCodeAt(slice.length - 1);
    assert.equal(lastCode >= 0xd800 && lastCode <= 0xdbff, false, `split high surrogate at index ${shown}`);
  }
  assert.equal(shown, emojiText.length);
});
