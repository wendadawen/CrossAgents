import { readFileSync } from "node:fs";
import assert from "node:assert/strict";
import test from "node:test";
import { teamPermissionChoice, teamPermissionValue } from "./permission.ts";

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
