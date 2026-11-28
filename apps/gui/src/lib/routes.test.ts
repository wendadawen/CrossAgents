import assert from "node:assert/strict";
import test from "node:test";
import { activeRootTab, backTargetForTab, buildHash, isDetailRoute, parseHash, routeTransitionDirection } from "./routes.ts";

test("parseHash and buildHash handle encoded segments cleanly", () => {
  assert.deepEqual(parseHash(""), []);
  assert.deepEqual(parseHash("#/"), []);
  assert.deepEqual(parseHash("#/s/Rex%20One/questions/q1"), ["s", "Rex One", "questions", "q1"]);
  assert.equal(buildHash("s", "Rex One"), "/s/Rex%20One");
});

test("activeRootTab maps all routes into the 4 top-level destinations", () => {
  assert.equal(activeRootTab([]), "chats");
  assert.equal(activeRootTab(["new"]), "chats");
  assert.equal(activeRootTab(["s", "agent-1"]), "chats");
  assert.equal(activeRootTab(["work", "w1"]), "chats");
  assert.equal(activeRootTab(["runs", "r1"]), "chats");
  assert.equal(activeRootTab(["todos"]), "todos");
  assert.equal(activeRootTab(["nodes"]), "nodes");
  assert.equal(activeRootTab(["git"]), "nodes");
  assert.equal(activeRootTab(["usage"]), "nodes");
  assert.equal(activeRootTab(["extensions", "ext-1"]), "nodes");
  assert.equal(activeRootTab(["settings"]), "settings");
  assert.equal(activeRootTab(["settings", "appearance"]), "settings");
  assert.equal(activeRootTab(["agents"]), "settings");
});

test("isDetailRoute accurately identifies root vs pushed detail screens", () => {
  assert.equal(isDetailRoute([]), false);
  assert.equal(isDetailRoute(["todos"]), false);
  assert.equal(isDetailRoute(["nodes"]), false);
  assert.equal(isDetailRoute(["settings"]), false);

  assert.equal(isDetailRoute(["new"]), true);
  assert.equal(isDetailRoute(["s", "rex"]), true);
  assert.equal(isDetailRoute(["settings", "appearance"]), true);
  assert.equal(isDetailRoute(["agents"]), true);
  assert.equal(isDetailRoute(["git"]), true);

  assert.deepEqual(backTargetForTab("chats"), []);
  assert.deepEqual(backTargetForTab("todos"), ["todos"]);
  assert.deepEqual(backTargetForTab("nodes"), ["nodes"]);
  assert.deepEqual(backTargetForTab("settings"), ["settings"]);
});

test("routeTransitionDirection classifies push, pop, tab, and no-op transitions", () => {
  assert.equal(routeTransitionDirection(["s", "a1"], ["s", "a1"]), "none");
  assert.equal(routeTransitionDirection([], ["s", "a1"]), "push");
  assert.equal(routeTransitionDirection(["settings"], ["settings", "appearance"]), "push");
  assert.equal(routeTransitionDirection(["s", "a1"], []), "pop");
  assert.equal(routeTransitionDirection(["settings", "appearance"], ["settings"]), "pop");
  assert.equal(routeTransitionDirection(["extensions"], ["extensions", "ext-1"]), "push");
  assert.equal(routeTransitionDirection(["extensions", "ext-1"], ["extensions"]), "pop");
  assert.equal(routeTransitionDirection(["runs", "r1"], ["runs", "r1", "tasks", "t1"]), "push");
  assert.equal(routeTransitionDirection(["runs", "r1", "tasks", "t1"], ["runs", "r1"]), "pop");
  assert.equal(routeTransitionDirection([], ["todos"]), "tab");
  assert.equal(routeTransitionDirection(["todos"], ["nodes"]), "tab");
  assert.equal(routeTransitionDirection(["nodes"], ["settings"]), "tab");
});
