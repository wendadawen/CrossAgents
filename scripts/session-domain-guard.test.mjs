import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), "utf8");

test("solo sessions have browser-only MCP credentials and cannot expose collaboration tools", () => {
  const collab = read("crates/hub/src/runtime/collab.rs");
  assert.match(collab, /store\.session_domain\(agent\.id\)/);
  assert.match(collab, /let attach_hub_mcp = supports_mcp && \(domain == SessionDomain::Solo \|\| team\)/);
  assert.doesNotMatch(collab, /is_solo_session/);
  const credentials = read("crates/hub/src/runtime/mod.rs");
  assert.match(credentials, /SessionDomain::Solo => \{\s*self\.work\.is_none\(\)\s*&& self\.execution\.is_none\(\)\s*&& work\.is_none\(\)\s*&& claim\.is_none\(\)/);
  assert.match(credentials, /SessionDomain::Team => work\.is_some\(\) && self\.work == work && self\.matches_claim\(claim\)/);
  assert.match(read("crates/hub/src/api/error.rs"), /identity\.matches_session\(domain, work, claim\.as_ref\(\)\)/);
  assert.match(read("crates/orchestrator/src/messaging/mod.rs"), /SessionDomain::Solo\) => return vec!\[Group::Browser\]/);
  assert.match(read("crates/orchestrator/src/tools/schema.rs"), /BROWSER: &\[Group\] = &\[Group::Browser, Group::Everyone\]/);

  const definitions = read("crates/orchestrator/src/tools/defs_run.rs") + read("crates/orchestrator/src/tools/defs_extra.rs");
  const tools = [...definitions.matchAll(/^\s*name: "([a-z_]+)",[^]*?groups: (\w+),/gm)];
  assert.equal(tools.filter(([, name]) => name.startsWith("browser_")).length, 13);
  for (const [, name, group] of tools) {
    assert.equal(group === "BROWSER", name.startsWith("browser_"), name);
  }
  assert.doesNotMatch(definitions, /name: "work_start"/);
  assert.doesNotMatch(read("crates/orchestrator/src/team.rs"), /async fn chat_spawn/);
});

test("the browser host capability is declared by the desktop relay and required by the Hub", () => {
  const desktop = read("apps/desktop/src-tauri/src/main.rs");
  assert.match(desktop, /append_pair\("browser", "true"\)/);
  const events = read("crates/hub/src/api/events.rs");
  assert.match(events, /let browser_host = query\.browser\.unwrap_or\(false\)\s*&& follow\s*&& agent\.is_none\(\)\s*&& grant\.can_serve_browser\(\)/);
  assert.match(events, /let viewer = browser_host\.then\(\|\| viewers\.attach\(\)\)/);
  assert.doesNotMatch(read("apps/gui/src/state/hub.ts"), /browser=true/);
  assert.doesNotMatch(read("crates/link-wasm/src/lib.rs"), /browser=true/);
});

test("the GUI creates work groups through their own API and uses persisted identity", () => {
  const api = read("apps/gui/src/api.ts");
  assert.match(api, /createAgent:[^\n]*"\/v1\/agents"/);
  assert.match(api, /createTeamAgent:[^\n]*"\/v1\/team-agents"/);
  assert.match(api, /createRun:[^\n]*"\/v1\/works"/);
  assert.match(read("apps/gui/src/features/conversation-list/model.ts"), /a\.session_domain !== "solo"/);
  assert.doesNotMatch(read("apps/gui/src/features/conversation-list/model.ts"), /spawned_by_agent/);
});
