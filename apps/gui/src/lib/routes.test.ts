import assert from "node:assert/strict";
import { test } from "node:test";
import {
  activeRootTab,
  backTargetForTab,
  buildHash,
  isDetailRoute,
  parentRouteOf,
  parseHash,
  routeTransitionDirection,
} from "./routes.ts";

test("parseHash and buildHash roundtrip encoded route segments", () => {
  const hash = buildHash("s", "agent name", "questions", "q/1");
  assert.deepEqual(parseHash(`#${hash}`), ["s", "agent name", "questions", "q/1"]);
});

test("parentRouteOf steps cleanly up nested and detail hierarchies", () => {
  assert.equal(parentRouteOf([]), null);
  assert.deepEqual(parentRouteOf(["new"]), []);
  assert.deepEqual(parentRouteOf(["s", "agent-1"]), []);
  assert.deepEqual(parentRouteOf(["todos"]), []);
  assert.deepEqual(parentRouteOf(["nodes"]), ["usage"]);
  assert.deepEqual(parentRouteOf(["settings"]), []);
  assert.deepEqual(parentRouteOf(["settings", "connection"]), ["settings"]);
  assert.deepEqual(parentRouteOf(["agents"]), ["settings"]);
  assert.deepEqual(parentRouteOf(["runs", "run-1"]), []);
  assert.deepEqual(parentRouteOf(["runs", "run-1", "tasks", "task-2"]), ["runs", "run-1"]);
  assert.deepEqual(parentRouteOf(["runs", "run-1", "delete"]), ["runs", "run-1"]);
  assert.deepEqual(parentRouteOf(["runs", "run-1", "graph"]), ["runs", "run-1"]);
  assert.deepEqual(parentRouteOf(["work", "work-1"]), []);
  assert.deepEqual(parentRouteOf(["work", "work-1", "round-2"]), ["work", "work-1"]);
  assert.deepEqual(parentRouteOf(["extensions"]), ["usage"]);
  assert.deepEqual(parentRouteOf(["extensions", "ext-a"]), ["extensions"]);
  assert.deepEqual(parentRouteOf(["ext", "ext-a", "page-1"]), ["extensions"]);
  assert.deepEqual(parentRouteOf(["usage"]), []);
  for (const tool of ["git", "expertise", "lessons"]) assert.deepEqual(parentRouteOf([tool]), ["usage"]);
});

test("工具's root is 用量: 节点 and the other tools step back to it", () => {
  assert.equal(isDetailRoute(["usage"]), false);
  assert.equal(isDetailRoute(["nodes"]), false);
  assert.equal(isDetailRoute(["git"]), true);
  assert.equal(activeRootTab(["usage"]), "nodes");
  assert.deepEqual(backTargetForTab("nodes"), ["usage"]);
  assert.equal(routeTransitionDirection(["usage"], ["nodes"]), "tab");
  assert.equal(routeTransitionDirection(["git"], ["usage"]), "pop");
});

test("routeTransitionDirection classifies push, pop, and tab changes accurately", () => {
  assert.equal(routeTransitionDirection([], ["new"]), "push");
  assert.equal(routeTransitionDirection(["new"], ["s", "a1"]), "push");
  assert.equal(routeTransitionDirection(["s", "a1"], []), "pop");
  assert.equal(routeTransitionDirection(["ext", "foo", "bar"], ["extensions"]), "pop");
  assert.equal(routeTransitionDirection(["settings", "about"], ["settings"]), "pop");
  assert.equal(routeTransitionDirection([], ["todos"]), "tab");
  assert.equal(routeTransitionDirection(["s", "a1"], ["s", "a1"]), "none");
  assert.equal(activeRootTab(["ext", "a", "b"]), "nodes");
  assert.deepEqual(backTargetForTab("settings"), ["settings"]);
  assert.equal(isDetailRoute(["runs", "r1"]), true);
});
