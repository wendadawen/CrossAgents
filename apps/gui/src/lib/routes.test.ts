import assert from "node:assert/strict";
import { test } from "node:test";
import {
  buildHash,
  isDetailRoute,
  isSettingsRoot,
  isToolRoot,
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
  assert.deepEqual(parentRouteOf(["nodes"]), []);
  assert.deepEqual(parentRouteOf(["settings"]), []);
  assert.deepEqual(parentRouteOf(["settings", "connection"]), ["settings"]);
  assert.deepEqual(parentRouteOf(["agents"]), ["settings"]);
  assert.deepEqual(parentRouteOf(["runs", "run-1"]), []);
  assert.deepEqual(parentRouteOf(["runs", "run-1", "tasks", "task-2"]), ["runs", "run-1"]);
  assert.deepEqual(parentRouteOf(["runs", "run-1", "delete"]), ["runs", "run-1"]);
  assert.deepEqual(parentRouteOf(["runs", "run-1", "graph"]), ["runs", "run-1"]);
  assert.deepEqual(parentRouteOf(["work", "work-1"]), []);
  assert.deepEqual(parentRouteOf(["work", "work-1", "round-2"]), ["work", "work-1"]);
  assert.deepEqual(parentRouteOf(["extensions"]), []);
  assert.deepEqual(parentRouteOf(["extensions", "ext-a"]), ["extensions"]);
  assert.deepEqual(parentRouteOf(["ext", "ext-a", "page-1"]), ["extensions"]);
  assert.deepEqual(parentRouteOf(["usage"]), []);
  for (const tool of ["git", "expertise", "lessons"]) assert.deepEqual(parentRouteOf([tool]), []);
});

test("every page but the list is pushed on it; 工具's pages are roots of their tab strip", () => {
  assert.equal(isDetailRoute([]), false);
  assert.equal(isDetailRoute(["todos"]), false);
  assert.equal(isDetailRoute(["usage"]), true);
  for (const tool of ["git", "expertise", "lessons", "extensions", "nodes"]) {
    assert.equal(isDetailRoute([tool]), true);
    assert.equal(isToolRoot([tool]), true);
  }
  assert.equal(isToolRoot(["usage"]), false);
  assert.equal(isToolRoot(["extensions", "ext-a"]), false);
  assert.equal(isDetailRoute(["extensions", "ext-a"]), true);
  assert.equal(isSettingsRoot(["settings"]), true);
  assert.equal(isSettingsRoot(["settings", "about"]), false);
  assert.equal(routeTransitionDirection(["git"], ["nodes"]), "tab");
  assert.equal(routeTransitionDirection(["git"], ["usage"]), "tab");
  assert.equal(routeTransitionDirection(["extensions"], ["extensions", "ext-a"]), "push");
});

test("routeTransitionDirection classifies push, pop, and tab changes accurately", () => {
  assert.equal(routeTransitionDirection([], ["new"]), "push");
  assert.equal(routeTransitionDirection(["new"], ["s", "a1"]), "push");
  assert.equal(routeTransitionDirection(["s", "a1"], []), "pop");
  assert.equal(routeTransitionDirection(["ext", "foo", "bar"], ["extensions"]), "pop");
  assert.equal(routeTransitionDirection(["settings", "about"], ["settings"]), "pop");
  assert.equal(routeTransitionDirection([], ["usage"]), "push");
  assert.equal(routeTransitionDirection(["usage"], []), "pop");
  assert.equal(routeTransitionDirection(["s", "a1"], ["s", "a1"]), "none");
  assert.equal(isDetailRoute(["runs", "r1"]), true);
});
