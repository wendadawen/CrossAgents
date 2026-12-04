import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { hubRequest, waitUntil } from "./harness.mjs";

const panel = 'aside.rail[aria-label="上下文"]';
const openPanel = [
  '.ca-chat-head button.view-toggle[aria-pressed="false"][aria-label="上下文"]',
  '.ca-chat-titles button[aria-expanded="false"][aria-label^="上下文 ·"]',
].join(", ");
const select = `${panel} select[aria-label="权限"]`;

/** The actual React panel, HTTP mutation and persisted work state, on both layouts. */
export async function verifyTeamPermission(page, hub, narrow, consoleErrors = []) {
  const ready = (expr, label) => waitUntil(page, expr, label, 10_000, consoleErrors);
  const call = async (method, path, body) => {
    const res = await hubRequest(hub.port, method, path, { token: hub.token, body });
    assert.ok(res.status >= 200 && res.status < 300, `${method} ${path}: ${res.status} ${res.text}`);
    return res.text ? res.json() : undefined;
  };
  const cwd = join(hub.home, `team-permission-${randomUUID()}`);
  mkdirSync(cwd);
  async function createWork(configs, teamPermission) {
    const lead = await call("POST", "/v1/team-agents", { plugin: "claude", cwd, config: { permission: "deny" } });
    const workers = [];
    for (const config of configs) {
      workers.push(await call("POST", "/v1/team-agents", { plugin: "claude", model: "sonnet", cwd, config }));
    }
    const run = await call("POST", "/v1/works", {
      request: "Team permission regression", planner: lead.id, worker: workers[0].id,
      team: workers.map(worker => worker.id), lead_place: "in_place",
      ...(teamPermission === undefined ? {} : { team_permission: teamPermission }),
    });
    await call("POST", `/v1/runs/${run.id}/cancel`, {});
    return { run, lead, workers };
  }
  const defaultFixture = await createWork([{}], "default");
  const mixed = await createWork([{ permission: "guard", effort: "high" }, { permission: "deny" }]);
  const path = `/v1/works/${mixed.run.work_id}`;
  const permissionPath = `${path}/team-permission`;
  const work = async () => (await call("GET", path)).work;
  const listed = async (id) => (await call("GET", "/v1/agents")).agents.find(agent => agent.id === id);
  assert.equal((await work()).team_permission, null);

  const picker = `document.querySelector(${JSON.stringify(select)})`;
  const ensurePanel = async () => {
    const rail = `document.querySelector(${JSON.stringify(panel)})`;
    const trigger = `document.querySelector(${JSON.stringify(openPanel)})`;
    await ready(`!!${rail} || !!${trigger}`, "Work inspector available");
    await page.evaluate(`document.querySelector('button[aria-label="工具与浏览器"][aria-pressed="true"]')?.click()`);
    await ready(`!!${rail} || !!${trigger}`, "Work inspector available after closing tools");
    await page.evaluate(`if (!${rail}) ${trigger}?.click()`);
    await ready(`[...document.querySelectorAll('aside[aria-label="上下文"] button[aria-expanded]')].some(b => b.textContent.includes('团队成员'))`, "Team members section");
    await page.evaluate(`[...document.querySelectorAll('aside[aria-label="上下文"] button[aria-expanded="false"]')].find(b => b.textContent.includes('团队成员'))?.click()`);
    await ready(`!!${picker}`, "Team permission picker visible");
  };
  const open = async (hash, workId) => {
    await page.evaluate(`location.hash = ${JSON.stringify(hash)}`);
    const row = `[data-row-key="team:${workId}"] [aria-current="page"]`;
    await ready(`location.hash === ${JSON.stringify(hash)} && !!document.querySelector('.ca-chat-head') && !!document.querySelector(${JSON.stringify(row)})`, "Work conversation loaded");
    await ensurePanel();
  };
  const chosen = (value) => ready(`${picker}?.value === ${JSON.stringify(value)} && !${picker}.disabled`, `Authority renders ${value || "default"}`);
  const change = (value) => page.evaluate(`(() => { const picker = ${picker}; picker.value = ${JSON.stringify(value)}; picker.dispatchEvent(new Event('change', {bubbles: true})); })()`);

  await open(`#/work/${defaultFixture.run.work_id}`, defaultFixture.run.work_id);
  await chosen("");
  assert.equal((await call("GET", `/v1/works/${defaultFixture.run.work_id}`)).work.team_permission, "default");
  await open(`#/work/${mixed.run.work_id}`, mixed.run.work_id);
  await chosen("unconfirmed");
  assert.equal(await page.evaluate(`document.querySelectorAll(${JSON.stringify(select)}).length`), 1);
  assert.match(await page.evaluate(`${picker}.selectedOptions[0].textContent`), /未统一/);
  await page.send("Page.reload");
  await ensurePanel();
  await chosen("unconfirmed");

  // All writes still go to the real Hub. Observe the request count and exercise an actual rejection.
  await page.evaluate(`(() => {
    const original = window.fetch;
    const trace = window.__teamPermission = {original, writes: [], reject: true};
    window.fetch = (...args) => {
      const path = new URL(String(args[0]), location.href).pathname;
      const init = args[1];
      if (init?.method === 'POST' || init?.method === 'PUT') {
        trace.writes.push({path, method: init.method, body: JSON.parse(init.body || '{}')});
        if (path === ${JSON.stringify(permissionPath)} && trace.reject) {
          trace.reject = false;
          return original.call(window, args[0], {...init, body: JSON.stringify({permission: 'invalid'})});
        }
      }
      return original.apply(window, args);
    };
  })()`);
  const writes = () => page.evaluate("window.__teamPermission.writes");
  try {
    await change("bypass");
    await ready(`${picker}?.value === 'unconfirmed' && !${picker}.disabled && !!document.querySelector('aside[aria-label="上下文"] [role=alert]')`, "Rejected update keeps authoritative state and shows error");
    assert.equal((await work()).team_permission, null);
    await change("bypass");
    await chosen("bypass");
    assert.equal((await work()).team_permission, "bypass");
    assert.equal((await listed(mixed.lead.id)).config.permission, "deny");
    assert.equal((await listed(mixed.workers[0].id)).config.effort, "high");
    assert.deepEqual((await writes()).filter(write => write.path === permissionPath).map(write => write.body), [{ permission: "bypass" }, { permission: "bypass" }]);
    assert.ok(!(await writes()).some(write => write.path.endsWith("/settings")), "Team choice must not fan out to agent settings");

    await page.evaluate(`[...document.querySelectorAll('aside[aria-label="上下文"] button')].find(b => b.textContent.includes('添加队员')).click()`);
    await ready(`document.querySelectorAll('aside[aria-label="上下文"] a[href^="#/s/"]').length >= 3`, "New teammate appears in the real work roster");
    const updated = await work();
    assert.equal(updated.team_permission, "bypass");
    assert.equal(updated.team.length, 3);
    const newId = updated.team.find(id => !mixed.workers.some(worker => worker.id === id));
    assert.ok(newId);
    assert.equal((await listed(newId)).config.permission, "bypass", "Hub projects the Work permission onto a new worker");
    const creates = (await writes()).filter(write => write.path === "/v1/team-agents");
    assert.equal(creates.length, 1);
    assert.ok(!Object.hasOwn(creates[0].body.config ?? {}, "permission"), "GUI does not stage a permission copy");

    await change("");
    await chosen("");
    assert.equal((await work()).team_permission, "default");
    assert.equal((await listed(newId)).config?.permission, undefined);
    assert.equal((await listed(mixed.lead.id)).config.permission, "deny");
    assert.deepEqual((await writes()).filter(write => write.path === permissionPath).at(-1).body, { permission: null });
  } finally {
    await page.evaluate("window.fetch = window.__teamPermission.original; delete window.__teamPermission");
  }
  await page.send("Page.reload");
  await ensurePanel();
  await chosen("");
  await open(`#/s/${mixed.workers[0].id}`, mixed.run.work_id);
  await chosen("");
  console.log(`[PASS] Real-Hub ${narrow ? "narrow" : "wide"} work team permission — unconfirmed, rejection, atomic choice, new worker and default across reload`);
}
