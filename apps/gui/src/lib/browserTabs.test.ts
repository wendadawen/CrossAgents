import assert from "node:assert/strict";
import { test } from "node:test";
import { OTHER_CONVERSATION, orphanTabs, ownedBy, refusal, visibleTabs } from "./browserTabs.ts";

const owners: Record<string, string> = { "web:a1": "A", "web:b1": "B", "web:a2": "A" };
const ownerOf = (tab: string) => owners[tab];

test("a web tab is shown only in its owner's toolbar", () => {
  const tabs = ["files", "web:a1", "web:b1", "background", "web:a2"];
  assert.deepEqual(visibleTabs(tabs, "A", ownerOf), ["files", "web:a1", "background", "web:a2"]);
  assert.deepEqual(visibleTabs(tabs, "B", ownerOf), ["files", "web:b1", "background"]);
});

test("with no conversation in front, or no owner, a web tab is shown nowhere", () => {
  assert.deepEqual(visibleTabs(["files", "web:a1", "web:x"], null, ownerOf), ["files"]);
  assert.deepEqual(visibleTabs(["web:x"], "A", ownerOf), []);
  assert.equal(ownedBy(undefined, undefined), false);
});

test("an agent may drive only its own tab", () => {
  assert.equal(refusal("A", "A"), null);
  assert.equal(refusal("B", "A"), OTHER_CONVERSATION);
  assert.equal(refusal(undefined, "A"), OTHER_CONVERSATION);
});

test("tabs of an archived or deleted conversation, or without owner, are orphans", () => {
  const tabs = ["files", "web:a1", "web:b1", "web:x"];
  assert.deepEqual(orphanTabs(tabs, new Set(["A"]), ownerOf), ["web:b1", "web:x"]);
  assert.deepEqual(orphanTabs(tabs, new Set(["A", "B"]), ownerOf), ["web:x"]);
});
