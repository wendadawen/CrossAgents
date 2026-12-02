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
  assert.deepEqual(parentRouteOf(["settings"]), []);
  assert.deepEqual(parentRouteOf(["settings", "hosts"]), ["settings"]);
  assert.deepEqual(parentRouteOf(["settings", "device"]), ["settings"]);
  assert.deepEqual(parentRouteOf(["settings", "services"]), ["settings"]);
  assert.deepEqual(parentRouteOf(["settings", "preferences"]), ["settings"]);
  assert.deepEqual(parentRouteOf(["work", "work-1"]), []);
  assert.deepEqual(parentRouteOf(["work", "work-1", "round-2"]), ["work", "work-1"]);
});

test("every page but the list is pushed on it", () => {
  assert.equal(isDetailRoute([]), false);
  assert.equal(isDetailRoute(["settings", "services"]), true);
  assert.equal(isSettingsRoot(["settings"]), true);
  assert.equal(isSettingsRoot(["settings", "preferences"]), false);
  assert.equal(routeTransitionDirection(["settings", "hosts"], ["settings", "device"]), "tab");
});

test("routeTransitionDirection classifies push, pop, and tab changes accurately", () => {
  assert.equal(routeTransitionDirection([], ["new"]), "push");
  assert.equal(routeTransitionDirection(["new"], ["s", "a1"]), "push");
  assert.equal(routeTransitionDirection(["s", "a1"], []), "pop");
  assert.equal(routeTransitionDirection(["settings", "preferences"], ["settings"]), "pop");
  assert.equal(routeTransitionDirection([], ["settings", "services"]), "push");
  assert.equal(routeTransitionDirection(["settings", "services"], []), "pop");
  assert.equal(routeTransitionDirection(["s", "a1"], ["s", "a1"]), "none");
  assert.equal(isDetailRoute(["work", "w1"]), true);
});

test("a round is shown on its work group's page; one with no group opens its Leader", () => {
  assert.equal(runHash({ id: "r1", work_id: "w1", planner: "a1" }), "#/work/w1/r1");
  assert.equal(runHash({ id: "r1", work_id: "w1", planner: "a1" }, "t1"), "#/work/w1/r1/t1");
  assert.equal(runHash({ id: "r1", work_id: null, planner: "a1" }, "t1"), "#/s/a1");
});
