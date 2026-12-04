import { readFileSync } from "node:fs";
import assert from "node:assert/strict";
import test from "node:test";
import { operationOf, operationSupport, type FeatureState } from "./featureModel.ts";
import { teamPermissionChoice, teamPermissionValue } from "./permission.ts";
import { permissionEditAccess } from "./permissionCapabilities.ts";

const read = (path: string) => readFileSync(new URL(path, import.meta.url), "utf8");

test("a historical work with no unified permission is distinguishable from explicit defaults", () => {
  assert.equal(teamPermissionChoice(null), "unconfirmed");
  assert.equal(teamPermissionChoice("default"), null);
  assert.equal(teamPermissionValue(null), "default");
  for (const permission of ["guard", "deny", "bypass"] as const) {
    assert.equal(teamPermissionChoice(permission), permission);
    assert.equal(teamPermissionValue(permission), permission);
  }
});

test("only the persisted team permission operation uses its admin refusal", () => {
  const operation = operationOf("PUT", "/v1/works/id/team-permission");
  assert.equal(operation, "work.team_permission");
  const state: FeatureState = { known: true, listed: ["work"], refused: { "agent.settings": "agent settings need admin" } };
  assert.deepEqual(permissionEditAccess(operationSupport(state, "work.team_permission")), { allowed: true });
  const refused: FeatureState = { ...state, refused: { ...state.refused, "work.team_permission": "work settings need admin" } };
  assert.deepEqual(permissionEditAccess(operationSupport(refused, "work.team_permission")), {
    allowed: false, reason: "修改权限需要「管理」（admin）级别。work settings need admin",
  });
  assert.deepEqual(permissionEditAccess({ refused: true }), {
    allowed: false, reason: "修改权限需要「管理」（admin）级别。",
  });
});

test("team permission has one Work mutation and no agent-side inheritance or approval writes", () => {
  const teamPanel = read("../features/session/TeamPanel.tsx");
  const connectedPanel = read("../features/session/RunSidePage.tsx");
  const approval = read("./usePlanApproval.ts");
  const row = read("../ui/TaskRowPicks.tsx");
  const agents = read("../state/teamAgents.ts");
  const submit = read("../features/home/useHomeSubmit.ts");
  const api = read("../api.ts");
  const cache = read("../state/hub.ts");
  assert.match(teamPanel, /teamPermissionChoice\(teamPermission\)/);
  assert.match(connectedPanel, /useOperation\("work\.team_permission"\)/);
  assert.match(connectedPanel, /hostOs=\{hubInfo\.data\?\.machine\?\.os\}/);
  assert.match(connectedPanel, /permissionAccess=\{permissionEditAccess\(settings\)\}/);
  assert.match(teamPanel, /permissionCapabilities\(\{\s*hostOs,/);
  assert.match(teamPanel, /cursorNative: cursorMembers\.length > 0/);
  assert.match(teamPanel, /cursorPlugin: members\.some\(\(agent\) => agent\.plugin === "cursor"\)/);
  assert.match(teamPanel, /access=\{permissionAccess\}/);
  assert.doesNotMatch(teamPanel, /\b(?:useHubInfo|useOperation)\b/);
  assert.match(teamPanel, /onSetWorkTeamPermission\(workId, p\)/);
  assert.match(connectedPanel, /api\.setWorkTeamPermission\(id, choice\);\s*patchWorkInCache\(updated\)/);
  assert.match(api, /request<Work>\("PUT", `\/v1\/works\/\$\{enc\(id\)\}\/team-permission`, \{ permission \}/);
  assert.match(cache, /patchHubResource<WorkDetail>\(`workDetail:\$\{work\.id\}`/);
  assert.doesNotMatch(teamPanel, /permissionOf|setPicked|onApplyPermission/);
  assert.doesNotMatch(approval, /applyPermission|setPerms|onPermChange/);
  assert.doesNotMatch(row, /PermissionPicks|onPermChange/);
  assert.doesNotMatch(agents, /permissionOf|configWithPermission/);
  assert.match(submit, /workPermission,\s*preset,/);
});
