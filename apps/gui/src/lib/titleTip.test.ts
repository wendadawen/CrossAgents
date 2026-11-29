import assert from "node:assert/strict";
import { test } from "node:test";
import { restoreTitle, stashTitle, tipText, type TipElement } from "./titleTip.ts";

/** A plain attribute bag standing in for an element. */
function fake(attrs: Record<string, string> = {}): TipElement & { attrs: Record<string, string> } {
  const bag = { ...attrs };
  return {
    attrs: bag,
    getAttribute: (n) => (n in bag ? bag[n] : null),
    setAttribute: (n, v) => {
      bag[n] = v;
    },
    removeAttribute: (n) => {
      delete bag[n];
    },
    hasAttribute: (n) => n in bag,
  };
}

test("hovering moves the title aside and leaving puts it back", () => {
  const el = fake({ title: "改名" });
  stashTitle(el);
  assert.deepEqual(el.attrs, { "data-tip": "改名" });
  assert.equal(tipText(el), "改名");
  restoreTitle(el);
  assert.deepEqual(el.attrs, { title: "改名" });
});

test("a title set during the hover is the newer one and is kept", () => {
  const el = fake({ title: "旧" });
  stashTitle(el);
  el.setAttribute("title", "新");
  restoreTitle(el);
  assert.deepEqual(el.attrs, { title: "新" });
});

test("an element without a title has no tooltip text and nothing to restore", () => {
  const el = fake({ class: "x" });
  stashTitle(el);
  restoreTitle(el);
  assert.equal(tipText(el), "");
  assert.deepEqual(el.attrs, { class: "x" });
});
