import assert from "node:assert/strict";
import { test } from "node:test";
import { applyOrder, moveKey } from "./listOrder.ts";

const id = (s: string) => s;

test("keys the order does not name come first, as they came; the rest by their place", () => {
  assert.deepEqual(applyOrder(["new", "a", "b", "c"], id, ["c", "a", "b"]), ["new", "c", "a", "b"]);
  assert.deepEqual(applyOrder(["a", "b"], id, []), ["a", "b"]);
  assert.deepEqual(applyOrder(["b", "x"], id, ["gone", "b"]), ["x", "b"]);
});

test("moving up or down swaps with the neighbour and pins every shown key", () => {
  assert.deepEqual(moveKey(["a", "b", "c"], [], "b", -1), ["b", "a", "c"]);
  assert.deepEqual(moveKey(["a", "b", "c"], [], "b", 1), ["a", "c", "b"]);
  // Keys of other lists keep their place after the shown ones.
  assert.deepEqual(moveKey(["a", "b"], ["x", "b", "a"], "a", 1), ["b", "a", "x"]);
});

test("no move past either end, nor of a key not shown", () => {
  assert.equal(moveKey(["a", "b"], [], "a", -1), null);
  assert.equal(moveKey(["a", "b"], [], "b", 1), null);
  assert.equal(moveKey(["a", "b"], [], "z", 1), null);
});

test("a moved list keeps its order when a new key arrives", () => {
  const order = moveKey(["a", "b", "c"], [], "c", -1)!;
  assert.deepEqual(applyOrder(["new", "a", "b", "c"], id, order), ["new", "a", "c", "b"]);
});
