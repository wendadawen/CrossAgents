import assert from "node:assert/strict";
import { test } from "node:test";
import { sameBrowserOwner, visibleTabs, visibleDock } from "./browserTabs.ts";

const scope = { hostId: "hub-a" };
const a = { scope, agentId: "A" };
const b = { scope, agentId: "B" };
const owners: Record<string, string> = { "web:a1": "A", "web:b1": "B", "web:a2": "A" };
const ownerOf = (tab: string) => owners[tab];

test("a web tab is shown only in its owner's toolbar", () => {
  const tabs = ["files", "web:a1", "web:b1", "background", "web:a2"];
  assert.deepEqual(visibleTabs(tabs, scope, a, ownerOf), ["files", "web:a1", "background", "web:a2"]);
  assert.deepEqual(visibleTabs(tabs, scope, b, ownerOf), ["files", "web:b1", "background"]);
});

test("with no conversation in front, no owner, or an old Hub activation, a web tab is shown nowhere", () => {
  assert.deepEqual(visibleTabs(["files", "web:a1", "web:x"], scope, null, ownerOf), ["files"]);
  assert.deepEqual(visibleTabs(["web:x"], scope, a, ownerOf), []);
  assert.deepEqual(visibleTabs(["web:a1"], { hostId: "hub-a" }, a, ownerOf), []);
  assert.equal(sameBrowserOwner(null, null), false);
});

test("an agent may drive only its own tab in the same Hub activation", () => {
  const other = { hostId: "hub-b" };
  assert.equal(sameBrowserOwner(a, { scope: other, agentId: "A" }), false);
  assert.equal(sameBrowserOwner(a, { scope: { hostId: "hub-a" }, agentId: "A" }), false);
  assert.equal(sameBrowserOwner(a, b), false);
  assert.equal(sameBrowserOwner(a, { scope, agentId: "A" }), true);
});

test("the dock's current tab never selects another conversation's browser", () => {
  const dock = { tabs: ["files", "web:a1", "web:b1"], active: "web:b1", open: true };
  assert.equal(visibleDock(dock, scope, a, ownerOf, () => true).active, "web:a1");
  assert.equal(visibleDock(dock, scope, b, ownerOf, () => true).active, "web:b1");
  assert.equal(visibleDock(dock, scope, null, ownerOf, () => true).active, "files");
  assert.equal(visibleDock(dock, { hostId: "hub-b" }, a, ownerOf, () => true).active, "files");
});
