import assert from "node:assert/strict";
import { test } from "node:test";
import { ScrollAnchor } from "./scrollAnchor.ts";

const geometry = (top: number, client = 600, height = 1600, width = 390) => ({ top, client, height, width });

function layout(anchor: ScrollAnchor, before: ReturnType<typeof geometry>, target: number | null) {
  assert.equal(anchor.scroll(before), false);
  assert.equal(anchor.layout(before), target);
  anchor.record({ ...before, top: target ?? before.top });
}

test("layout changes keep following through repeated keyboard and streamed content frames", () => {
  const anchor = new ScrollAnchor(true);
  anchor.record(geometry(1000));
  for (const [before, target] of [
    [geometry(1000, 520), 1080],
    [geometry(1080, 410, 1660), 1250],
    [geometry(1250, 340, 1780), 1440],
    [geometry(1180, 600, 1780), 1180], // browser clamps before reporting scroll
  ] as const) {
    layout(anchor, before, target);
    assert.equal(anchor.scroll({ ...before, top: target }), false);
    assert.equal(anchor.following, true);
  }
});

test("orientation reflow can clamp against an intermediate range before the final layout is delivered", () => {
  const anchor = new ScrollAnchor(true);
  // CI 47276645423: the delivered frame had top=11383, max=11837, client=12.
  // Model the transient shorter range clamping the browser before that delivery.
  anchor.record(geometry(11837, 600, 12437));
  const landscape = geometry(11383, 12, 11849, 844);
  layout(anchor, landscape, 11837);
  assert.equal(anchor.following, true);
  // A transient clamp can also leave a gap after the size returns to its last sample.
  layout(anchor, { ...landscape, top: 11383 }, 11837);
  assert.equal(anchor.following, true);
});

test("layout clamping never resumes a history reader, but actual scrolling can", () => {
  const anchor = new ScrollAnchor(true);
  anchor.record(geometry(1000));
  anchor.input("up", geometry(1000));
  assert.equal(anchor.scroll(geometry(800)), true);
  anchor.endInput();
  assert.equal(anchor.following, false);
  layout(anchor, geometry(700, 900), null);
  assert.equal(anchor.scroll(geometry(700, 900)), false);
  layout(anchor, geometry(700, 600), null);
  anchor.input("down", geometry(700));
  assert.equal(anchor.scroll(geometry(1000)), true);
  assert.equal(anchor.following, true);
});

test("explicit history navigation stays browsing through layout and its own scroll events", () => {
  const anchor = new ScrollAnchor(true);
  anchor.record(geometry(1000));
  anchor.input("down", geometry(1000));
  anchor.browse();
  anchor.record(geometry(700));
  layout(anchor, geometry(975), null);
  layout(anchor, geometry(975, 400), null);
  assert.equal(anchor.following, false);
});

test("upward user intent during resize can leave the bottom before the native scroll is delivered", () => {
  const anchor = new ScrollAnchor(true);
  anchor.record(geometry(1000));
  anchor.input("up", geometry(1000));
  layout(anchor, geometry(820, 500), null);
  assert.equal(anchor.following, false);
});

test("width reflow and browser reading-anchor adjustments preserve browsing intent", () => {
  const anchor = new ScrollAnchor(false);
  anchor.record(geometry(800));
  layout(anchor, geometry(980, 600, 1600, 844), null);
  layout(anchor, geometry(1000, 600, 1600, 844), null);
  assert.equal(anchor.following, false);
});

test("scrollbar movement changes intent while the gesture is active", () => {
  const anchor = new ScrollAnchor(true);
  anchor.record(geometry(1000));
  anchor.input("scrollbar", geometry(1000));
  assert.equal(anchor.scroll(geometry(400)), true);
  assert.equal(anchor.following, false);
  assert.equal(anchor.scroll(geometry(950)), true);
  assert.equal(anchor.following, true);
  anchor.endInput();
  layout(anchor, geometry(400), 1000);
  assert.equal(anchor.following, true);
});

test("downward input at a clamped bottom explicitly resumes following", () => {
  const anchor = new ScrollAnchor(false);
  anchor.record(geometry(700));
  anchor.input("down", geometry(700));
  layout(anchor, geometry(700, 900), null);
  assert.equal(anchor.following, false);
  anchor.input("down", geometry(700, 900));
  assert.equal(anchor.following, true);
});

test("a downward gesture cannot detach following after an intermediate clamp", () => {
  const anchor = new ScrollAnchor(true);
  anchor.input("down", geometry(1000));
  layout(anchor, geometry(800), 1000);
  assert.equal(anchor.following, true);
});
