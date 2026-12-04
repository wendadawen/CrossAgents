import assert from "node:assert/strict";
import { test } from "node:test";
import { ScrollAnchor } from "./scrollAnchor.ts";

const geometry = (top: number, client = 600, height = 1600, width = 390) => ({ top, client, height, width });

test("layout changes keep following through repeated keyboard and streamed content frames", () => {
  const anchor = new ScrollAnchor(true);
  anchor.record(geometry(1000));
  for (const [before, target] of [
    [geometry(1000, 520), 1080],
    [geometry(1080, 410, 1660), 1250],
    [geometry(1250, 340, 1780), 1440],
    [geometry(1180, 600, 1780), 1180], // browser clamps before reporting scroll
  ] as const) {
    assert.equal(anchor.scroll(before), false);
    assert.equal(anchor.layout(before), target);
    anchor.record({ ...before, top: target });
    assert.equal(anchor.scroll({ ...before, top: target }), false);
    assert.equal(anchor.following, true);
  }
});

test("layout clamping never resumes a history reader, but actual scrolling can", () => {
  const anchor = new ScrollAnchor(true);
  anchor.record(geometry(1000));
  assert.equal(anchor.scroll(geometry(800)), true);
  assert.equal(anchor.following, false);
  assert.equal(anchor.scroll(geometry(700, 900)), false);
  assert.equal(anchor.layout(geometry(700, 900)), null);
  anchor.record(geometry(700, 900));
  assert.equal(anchor.scroll(geometry(700, 900)), false);
  assert.equal(anchor.layout(geometry(700, 600)), null);
  anchor.record(geometry(700));
  assert.equal(anchor.scroll(geometry(1000)), true);
  assert.equal(anchor.following, true);
});

test("explicit history navigation stays browsing through layout and its own scroll event", () => {
  const anchor = new ScrollAnchor(true);
  anchor.record(geometry(1000));
  anchor.browse();
  anchor.record(geometry(975));
  assert.equal(anchor.scroll(geometry(975)), false);
  assert.equal(anchor.layout(geometry(975, 400)), null);
  assert.equal(anchor.following, false);
});

test("upward user movement during resize can leave the bottom", () => {
  const anchor = new ScrollAnchor(true);
  anchor.record(geometry(1000));
  assert.equal(anchor.scroll(geometry(820, 500)), true);
  assert.equal(anchor.following, false);
});

test("width reflow and browser reading-anchor adjustments preserve browsing intent", () => {
  const anchor = new ScrollAnchor(false);
  anchor.record(geometry(800));
  const rotated = geometry(980, 600, 1600, 844);
  assert.equal(anchor.scroll(rotated), false);
  assert.equal(anchor.layout(rotated), null);
  anchor.record(rotated);
  assert.equal(anchor.scroll(rotated), false);
  assert.equal(anchor.following, false);
});
