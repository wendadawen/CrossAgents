import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), "utf8");

test("solo sessions cannot mount the collaboration MCP or expose the retired conversion tools", () => {
  const collab = read("crates/hub/src/runtime/collab.rs");
  assert.match(collab, /store\.session_domain\(agent\.id\)/);
  assert.match(collab, /let attach_collab_mcp = supports_mcp && team/);
  assert.doesNotMatch(collab, /is_solo_session/);
  const tools = read("crates/orchestrator/src/tools/defs_run.rs");
  assert.doesNotMatch(tools, /name: "work_start"/);
  assert.doesNotMatch(read("crates/orchestrator/src/team.rs"), /async fn chat_spawn/);
});

test("the GUI creates work groups through their own API and uses persisted identity", () => {
  const api = read("apps/gui/src/api.ts");
  assert.match(api, /createAgent:[^\n]*"\/v1\/agents"/);
  assert.match(api, /createTeamAgent:[^\n]*"\/v1\/team-agents"/);
  assert.match(api, /createRun:[^\n]*"\/v1\/works"/);
  assert.match(read("apps/gui/src/features/conversation-list/model.ts"), /a\.session_domain !== "solo"/);
  assert.doesNotMatch(read("apps/gui/src/features/conversation-list/model.ts"), /spawned_by_agent/);
});
