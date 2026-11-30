import assert from "node:assert/strict";
import { test } from "node:test";
import {
  buildHash,
  isDetailRoute,
  isSettingsRoot,
  parentRouteOf,
  parseHash,
  routeTransitionDirection,
  runHash,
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
  assert.deepEqual(parentRouteOf(["settings", "extensions", "ext-a"]), ["settings", "extensions"]);
  assert.deepEqual(parentRouteOf(["ext", "ext-a", "page-1"]), ["settings", "extensions"]);
  assert.deepEqual(parentRouteOf(["settings", "usage"]), ["settings"]);
});

test("every page but the list is pushed on it", () => {
  assert.equal(isDetailRoute([]), false);
  assert.equal(isDetailRoute(["todos"]), false);
  assert.equal(isDetailRoute(["settings", "usage"]), true);
  assert.equal(isSettingsRoot(["settings"]), true);
  assert.equal(isSettingsRoot(["settings", "about"]), false);
  assert.equal(routeTransitionDirection(["settings", "git"], ["settings", "nodes"]), "tab");
  assert.equal(routeTransitionDirection(["settings", "extensions"], ["settings", "extensions", "ext-a"]), "push");
});

test("routeTransitionDirection classifies push, pop, and tab changes accurately", () => {
  assert.equal(routeTransitionDirection([], ["new"]), "push");
  assert.equal(routeTransitionDirection(["new"], ["s", "a1"]), "push");
  assert.equal(routeTransitionDirection(["s", "a1"], []), "pop");
  assert.equal(routeTransitionDirection(["ext", "foo", "bar"], ["settings", "extensions"]), "pop");
  assert.equal(routeTransitionDirection(["settings", "about"], ["settings"]), "pop");
  assert.equal(routeTransitionDirection([], ["settings", "usage"]), "push");
  assert.equal(routeTransitionDirection(["settings", "usage"], []), "pop");
  assert.equal(routeTransitionDirection(["s", "a1"], ["s", "a1"]), "none");
  assert.equal(isDetailRoute(["runs", "r1"]), true);
});

test("a round is shown on its work group's page; one with no group opens its Leader", () => {
  assert.equal(runHash({ id: "r1", work_id: "w1", planner: "a1" }), "#/work/w1/r1");
  assert.equal(runHash({ id: "r1", work_id: "w1", planner: "a1" }, "t1"), "#/work/w1/r1/t1");
  assert.equal(runHash({ id: "r1", work_id: null, planner: "a1" }, "t1"), "#/s/a1");
});
