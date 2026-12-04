import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { existsSync, mkdirSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { launchCdpBrowser } from "../cdp-browser.mjs";
import { hubRequest, noSandbox, sleep, startGuiProxyServer, waitUntil } from "./harness.mjs";

const directive = (tool, args) => `[call ${tool} ${JSON.stringify(args)}]`;

// CI uses the actual mock-agent ACP process, Git workspace, shell verifier, SQLite, HTTP and Chromium.
export async function runVerificationOutcome(binPath, startHub) {
  const mock = resolve(process.env.CROSSAGENTS_MOCK_AGENT || join(dirname(binPath), process.platform === "win32" ? "crossagents-mock-agent.exe" : "crossagents-mock-agent"));
  assert.ok(existsSync(mock), "CI must build the mock ACP agent");
  const hub = await startHub(binPath, { pluginConfig: `
[plugins.verification]
command = [${JSON.stringify(mock.replaceAll("\\", "/"))}]
models = ["fixture"]
` });
  const repo = join(hub.home, "verification-repo");
  mkdirSync(repo);
  const git = (...args) => execFileSync("git", args, { cwd: repo, encoding: "utf8" }).trim();
  git("init", "-b", "main");
  git("config", "user.name", "Verification E2E");
  git("config", "user.email", "verification@example.invalid");
  writeFileSync(join(repo, "base.txt"), "base\n");
  git("add", "base.txt");
  git("commit", "-m", "base");

  const call = async (method, path, body) => {
    const response = await hubRequest(hub.port, method, path, { token: hub.token, body });
    assert.ok(response.status >= 200 && response.status < 300, `${method} ${path}: ${response.status} ${response.text}`);
    return response.text ? response.json() : undefined;
  };
  async function until(read, predicate, label) {
    const deadline = Date.now() + 15_000;
    let last;
    while (Date.now() < deadline) {
      last = await read();
      if (predicate(last)) return last;
      await sleep(50);
    }
    assert.fail(`${label}: ${JSON.stringify(last)}`);
  }
  const lead = await call("POST", "/v1/team-agents", { name: "Verification Lead", cwd: repo, plugin: "verification", model: "fixture" });
  const worker = await call("POST", "/v1/team-agents", { name: "Verification Worker", cwd: repo, plugin: "verification", model: "fixture" });
  const plan = [
    { key: "pass", title: "Actual passing check", spec: { goal: `[write pass.txt=pass] ${directive("task_complete", { task_id: "{task_id}", summary: "pass reported" })}`, acceptance: ["echo passing-evidence"] } },
    { key: "fail", title: "Actual failing check", depends_on: ["pass"], spec: { goal: `[write fail.txt=fail] ${directive("task_complete", { task_id: "{task_id}", summary: "failure reported" })}`, acceptance: ["echo failure-evidence; exit 7"] } },
  ];
  const run = await call("POST", "/v1/works", {
    request: directive("plan_submit", { tasks: plan }), planner: lead.id, worker: worker.id, team: [worker.id], lead_place: "in_place",
  });
  const path = `/v1/runs/${run.id}`;
  const read = () => call("GET", path);
  const byKey = (detail, key) => detail.tasks.find(task => task.key === key);
  const taskAt = async (key, status) => byKey(await until(read, d => byKey(d, key)?.status === status, `${key} is ${status}`), key);
  await until(read, d => d.run.status === "awaiting_approval", "plan waits for approval");
  await call("POST", `${path}/approve`, {});
  const passed = await taskAt("pass", "passed");
  const accepted = passed.report.checks[0];
  assert.ok(accepted.execution_id);
  assert.equal(accepted.outcome.kind, "started");
  assert.deepEqual(accepted.outcome.root, { kind: "exited", code: 0 });
  assert.equal(accepted.outcome.completion.kind, "finished");
  assert.equal(passed.report.receipt.sha, passed.report.verified_sha);
  assert.deepEqual(passed.report.receipt.commands, ["echo passing-evidence"]);
  assert.match(accepted.output, /passing-evidence/);
  assert.equal(Object.hasOwn(accepted, "passed"), false);
  assert.equal(Object.hasOwn(accepted, "exit_code"), false);

  const send = text => call("POST", `/v1/agents/${lead.id}/messages`, { text });
  await send(directive("workspace_run", { task: "pass", command: "echo timeout-evidence; sleep 4", timeout_secs: 1 }));
  const readTrace = () => call("GET", `${path}/trace`);
  const traced = await until(readTrace, t => t.tasks.find(task => task.task_id === passed.id)?.lane.commands.some(c => c.checker), "workspace_run recorded its execution");
  const command = traced.tasks.find(task => task.task_id === passed.id).lane.commands.find(c => c.checker);
  assert.ok(command.execution_id);
  assert.equal(command.outcome.kind, "started");
  assert.equal(command.outcome.completion.kind, "timed_out");
  assert.equal(Object.hasOwn(command, "exit_code"), false);

  await send(directive("task_accept", { task: "pass" }));
  const merged = await taskAt("pass", "merged");
  assert.equal(merged.report.merged_sha, passed.report.receipt.sha);
  const failed = await taskAt("fail", "passed");
  assert.deepEqual(failed.report.checks[0].outcome.root, { kind: "exited", code: 7 });
  assert.match(failed.report.checks[0].output, /failure-evidence/);

  let proxy;
  let page;
  const errors = [];
  try {
    proxy = await startGuiProxyServer(hub.port, hub.token);
    page = await launchCdpBrowser({ width: 1280, height: 844, noSandbox, onConsoleError: msg => errors.push(msg) });
    const route = task => `#/work/${run.work_id}/${run.id}/${task.id}`;
    const ready = (expression, label) => waitUntil(page, expression, label, 12_000, errors);
    const detailSelector = task => `document.querySelector('[data-task-detail="${task.id}"]')`;
    const show = async (task, disposition) => {
      await page.evaluate(`location.hash = ${JSON.stringify(route(task))}`);
      await ready(`!!${detailSelector(task)}?.querySelector('[data-verification="${disposition}"]')`, `${task.key} displays ${disposition}`);
    };
    await page.navigate(`${proxy.url}/${route(merged)}`);
    await ready(`!!${detailSelector(merged)}?.querySelector('[data-verification="passed"]')`, "verified merge displays real passage");
    await page.evaluate(`${detailSelector(merged)}.querySelector('[data-testid="verification-history"] > summary').click()`);
    await ready(`!!${detailSelector(merged)}?.querySelector('[data-history-command="timed_out"]') && !!${detailSelector(merged)}?.querySelector('[data-history-check="passed"]')`, "typed command timeout and actual check history");
    await show(failed, "failed");
    assert.ok(await page.evaluate(`${detailSelector(failed)}.innerText.includes("failure-evidence")`));

    await send(directive("task_accept", { task: "fail", force: true, reason: "manual override evidence" }));
    const forced = await taskAt("fail", "merged");
    assert.equal(forced.report.forced, "manual override evidence");
    await show(forced, "forced");
    assert.ok(await page.evaluate(`${detailSelector(forced)}.innerText.includes("manual override evidence") && ${detailSelector(forced)}.innerText.includes("failure-evidence")`));

    // A pre-receipt historical row has only unreliable legacy fields. Read it through the real Hub's
    // deserializer and then the same UI, rather than stubbing a modern unknown result in the browser.
    const old = { ...merged, id: randomUUID(), key: "historical", title: "Historical check", report: { ...merged.report, receipt: null, passed_on: null,
      checks: [{ command: "old check", passed: true, exit_code: 0, output: "historical evidence" }] } };
    const db = new DatabaseSync(join(hub.home, "state.db"));
    try {
      db.exec("PRAGMA busy_timeout=5000");
      db.prepare("INSERT INTO tasks (id, run_id, status, created_at, updated_at, data) VALUES (?, ?, ?, ?, ?, ?)")
        .run(old.id, run.id, old.status, old.created_at, old.updated_at, JSON.stringify(old));
    } finally { db.close(); }
    const persisted = byKey(await read(), old.key);
    assert.equal(persisted.report.checks[0].outcome.kind, "unknown");
    assert.equal(persisted.report.checks[0].execution_id, null);
    // Reload to invalidate the shared run-detail cache after the historical fixture insertion.
    await page.navigate(`${proxy.url}/?history=1${route(old)}`);
    await ready(`!!${detailSelector(old)}?.querySelector('[data-verification="unknown"]')`, "historical purported pass is unknown");
    assert.ok(await page.evaluate(`${detailSelector(old)}.innerText.includes("历史结果未知") && ${detailSelector(old)}.innerText.includes("historical evidence")`));
    assert.deepEqual(errors, [], "Chrome verification outcome errors");
  } finally {
    await page?.close();
    await proxy?.close();
  }
}
