import assert from "node:assert/strict";
import { test } from "node:test";
import {
  FEATURES,
  featureOf,
  hiddenByHub,
  missingText,
  offeredOf,
  operationOf,
  operationSupport,
  supportOf,
  type FeatureState,
} from "./featureModel.ts";
import {
  currentState,
  forgetHub,
  noteForbidden,
  noteHub,
} from "./features.ts";

test("a request belongs to the entry it came from", () => {
  assert.equal(featureOf("/v1/git/branches?path=C%3A%2Fx"), undefined);
  assert.equal(featureOf("/v1/works"), "work");
  assert.equal(featureOf("/v1/works/abc"), "work");
  assert.equal(featureOf("/v1/runs/abc/apply"), "apply");
  assert.equal(featureOf("/v1/runs/abc/integration"), "apply");
  // 设备: the list and one device's revoke.
  assert.equal(featureOf("/v1/devices"), "devices");
  assert.equal(featureOf("/v1/devices/0193-abc"), "devices");
  // Everything else belongs to no feature and is never gated.
  assert.equal(featureOf("/v1/info"), undefined);
  assert.equal(featureOf("/v1/runs/abc"), undefined);
  assert.equal(featureOf("/v1/workspaces"), undefined);
  assert.equal(featureOf("/v1/agents/abc/files/tree?path="), undefined);
});

test("a 403 inside a page is kept by the operation, not by the whole entry", () => {
  // 设备: reading the list is read; revoking is admin (#retier's access.rs).
  assert.equal(operationOf("GET", "/v1/devices"), "devices");
  assert.equal(operationOf("DELETE", "/v1/devices/0193-abc"), "devices.revoke");
  assert.equal(operationOf("POST", "/v1/devices/0193-abc/level"), "devices.revoke");
  assert.equal(operationOf("POST", "/v1/devices/0193-abc/name"), "devices.revoke");
  assert.equal(operationOf("POST", "/v1/hub/name"), "devices.revoke");
  // Agent settings and repos/init became admin, so their 403s grey only these controls.
  assert.equal(operationOf("POST", "/v1/agents/Rex/settings"), "agent.settings");
  assert.equal(operationOf("PUT", "/v1/works/id/team-permission"), "work.team_permission");
  assert.equal(operationOf("POST", "/v1/repos/init"), "repos.init");
  assert.equal(operationOf("GET", "/v1/repos/init"), undefined);
  assert.equal(operationOf("POST", "/v1/agents/Rex/messages"), undefined);

  forgetHub();
  noteHub([...FEATURES]);
  noteForbidden("DELETE", "/v1/devices/abc", "this credential needs admin");
  // The entry still reads its list; only the button is refused.
  assert.deepEqual(supportOf(currentState(), "devices"), { known: true, show: true, disabled: false });
  assert.deepEqual(operationSupport(currentState(), "devices.revoke"), { refused: true, reason: "this credential needs admin" });
  // A page-level 403 still greys the page itself.
  noteForbidden("GET", "/v1/devices", "this credential can only read");
  assert.deepEqual(supportOf(currentState(), "devices"), { known: true, show: true, disabled: true, reason: "this credential can only read" });
});

test("before the hub answers, nothing is shown yet", () => {
  assert.deepEqual(supportOf({ known: false, listed: [], refused: {} }, "work"), { known: false, show: false, disabled: false });
  assert.deepEqual(hiddenByHub({ known: false, listed: [], refused: {} }), []);
});

test("a listed entry shows; one the hub left out stays hidden", () => {
  const state: FeatureState = { known: true, listed: ["work", "apply"], refused: {} };
  assert.deepEqual(supportOf(state, "work"), { known: true, show: true, disabled: false });
  assert.deepEqual(supportOf(state, "devices"), { known: true, show: false, disabled: false });
  assert.deepEqual(hiddenByHub(state), ["devices", "link"]);
});

test("a 403 keeps the entry, greyed, quoting the hub", () => {
  const state: FeatureState = { known: true, listed: [...FEATURES], refused: { work: "需要 read 级别" } };
  assert.deepEqual(supportOf(state, "work"), { known: true, show: true, disabled: true, reason: "需要 read 级别" });
  // Another entry is unaffected.
  assert.deepEqual(supportOf(state, "apply"), { known: true, show: true, disabled: false });
});

test("the store follows /v1/info and 403s, and a new connection forgets refusals", () => {
  forgetHub();
  assert.equal(currentState().known, false);

  noteHub(["apply", "unknown-name"]);
  assert.deepEqual(currentState().listed, ["apply"]);

  noteForbidden("POST", "/v1/runs/abc/apply", "这个凭据只能读");
  assert.deepEqual(supportOf(currentState(), "apply"), { known: true, show: true, disabled: true, reason: "这个凭据只能读" });
  // A feature the hub did not list is hidden anyway, so its refusal is not kept.
  noteForbidden("GET", "/v1/works", "没这个权限");
  assert.equal(currentState().refused.work, undefined);

  noteHub([...FEATURES]);
  assert.deepEqual(currentState().refused, {});
});

test("the version tooltip names what the hub's list leaves out", () => {
  assert.deepEqual(offeredOf({ known: true, listed: ["work"], refused: {} }), ["work"]);
  assert.match(missingText({ known: true, listed: ["work"], refused: {} }), /应用到原目录、设备/);
  assert.equal(missingText({ known: true, listed: [...FEATURES], refused: {} }), "");
  assert.equal(missingText({ known: false, listed: [], refused: {} }), "");
});
