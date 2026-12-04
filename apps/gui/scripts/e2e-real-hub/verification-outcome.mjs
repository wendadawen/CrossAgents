import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { existsSync, mkdirSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { launchCdpBrowser } from "../cdp-browser.mjs";
import { hubRequest, noSandbox, openTeamPane, sleep, startGuiProxyServer, waitUntil } from "./harness.mjs";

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
  const gitAt = (cwd, ...args) => execFileSync("git", args, { cwd, encoding: "utf8" }).trim();
  const git = (...args) => gitAt(repo, ...args);
  git("init", "-b", "main");
  git("config", "user.name", "Verification E2E");
  git("config", "user.email", "verification@example.invalid");
  writeFileSync(join(repo, "base.txt"), "base\n");
  writeFileSync(join(repo, "crossagents.toml"), "[run]\nchecks = ['git grep -q allowed -- pass.txt']\n");
  git("add", "base.txt", "crossagents.toml");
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
    { key: "pass", title: "Actual passing check", spec: { goal: directive("task_ask", { task_id: "{task_id}", question: "Ready to verify the passing task?" }), acceptance: ["echo passing-evidence"] } },
    { key: "fail", title: "Actual failing check", depends_on: ["pass"], spec: { goal: `[write fail.txt=fail] ${directive("task_complete", { task_id: "{task_id}", summary: "failure reported" })}`, acceptance: ["echo failure-evidence; exit 7"], max_returns: 3 } },
  ];
  // The real ACP fixture starts an execute tool without sending a terminal result.
  plan[0].spec.goal = `[running] ${plan[0].spec.goal}`;
  const run = await call("POST", "/v1/works", {
    request: directive("plan_submit", { tasks: plan }), planner: lead.id, worker: worker.id, team: [worker.id], lead_place: "worktree",
  });
  const path = `/v1/runs/${run.id}`;
  const read = () => call("GET", path);
  const byKey = (detail, key) => detail.tasks.find(task => task.key === key);
  const taskAt = async (key, status) => byKey(await until(read, d => byKey(d, key)?.status === status, `${key} is ${status}`), key);
  const send = text => call("POST", `/v1/agents/${run.planner}/messages`, { text });
  await until(read, d => d.run.status === "awaiting_approval", "plan waits for approval");
  await call("POST", `${path}/approve`, {});
  await taskAt("pass", "waiting_answer");
  await send(directive("task_answer", {
    task: "pass",
    answer: `[write pass.txt=pass] ${directive("task_complete", { task_id: "{task_id}", summary: "pass reported" })}`,
  }));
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

  const transcript = () => call("GET", `/v1/agents/${run.planner}/transcript`);
  const readTrace = () => call("GET", `${path}/trace`);
  const outputOf = turn => turn.items.filter(item => item.type === "output").map(item => item.text).join("\n");
  const sendAndWait = async text => {
    const tool = text.split(" ")[1];
    const sent = await send(text);
    const find = t => t.entries.find(entry => entry.kind === "turn" && entry.message_id === sent.message_id);
    let turn;
    try {
      turn = find(await until(transcript, t => !!find(t)?.completed_at,
        `lead tool call completed: ${text}; admission=${JSON.stringify(sent)}`));
    } catch (error) {
      const trace = await readTrace();
      console.error(`Lead tool timeout: ${JSON.stringify({ directive: text, admission: sent,
        turns: trace.lead.turns.filter(turn => turn.message_id === sent.message_id),
        mcp: trace.lead.mcp_requests.filter(request => request.tool === tool && request.agent === run.planner) })}`);
      throw error;
    }
    const trace = await readTrace();
    const mcp = trace.lead.mcp_requests.filter(request => request.tool === tool &&
      request.agent === run.planner && request.at >= turn.started_at && request.at <= turn.completed_at);
    const diagnostic = JSON.stringify({ directive: text, admission: sent, turn, mcp });
    console.log(`Lead tool response: ${diagnostic}`);
    assert.equal(turn.stop_reason, "end_turn", diagnostic);
    assert.ok(outputOf(turn).includes(`called ${tool}: `), diagnostic);
    return turn;
  };
  const disposition = (detail, task) => detail.task_verification?.[task.id];
  assert.equal(disposition(await read(), passed), "current");
  await send(directive("workspace_run", { task: "pass", command: "echo timeout-evidence; sleep 4", timeout_secs: 1 }));
  const commandsForPass = t => t.tasks.find(task => task.task_id === passed.id)?.lane.commands ?? [];
  const mcpWorkspaceRun = t => t.lead.mcp_requests.find(request => request.tool === "workspace_run" && request.lifecycle.state === "terminal" && request.execution?.lifecycle.state === "terminal");
  const traced = await until(readTrace, t => {
    const commands = commandsForPass(t);
    return commands.some(c => c.evidence.kind === "local_executor")
      && commands.some(c => c.evidence.kind === "vendor_tool" && c.evidence.lifecycle.state === "terminal")
      && !!mcpWorkspaceRun(t);
  }, "local executor, independent MCP receipt and ACP observation are all recorded");
  const command = commandsForPass(traced).find(c => c.evidence.kind === "local_executor");
  assert.ok(command.evidence.execution_id);
  assert.equal(command.evidence.outcome.kind, "started");
  assert.equal(command.evidence.outcome.completion.kind, "timed_out");
  const mcp = mcpWorkspaceRun(traced);
  assert.deepEqual(mcp.execution.key.request, mcp.key);
  assert.notEqual(mcp.execution.key.execution_id, command.evidence.execution_id);
  assert.equal(mcp.lifecycle.outcome.kind, "succeeded");
  assert.equal(mcp.execution.lifecycle.outcome.kind, "succeeded");
  const vendor = commandsForPass(traced).find(c => c.evidence.kind === "vendor_tool" && c.evidence.lifecycle.state === "terminal");
  assert.ok(vendor.evidence.key.session_instance_id);
  assert.ok(vendor.evidence.key.message_id);
  assert.equal(vendor.evidence.lifecycle.outcome.kind, "unknown");
  for (const row of [command, vendor]) {
    for (const field of ["exit_code", "execution_id", "outcome", "checker", "tool_call_key", "tool_lifecycle"]) {
      assert.equal(Object.hasOwn(row, field), false, `obsolete command trace field ${field}`);
    }
  }

  let proxy;
  let page;
  const errors = [];
  try {
    proxy = await startGuiProxyServer(hub.port, hub.token);
    page = await launchCdpBrowser({ width: 1280, height: 844, noSandbox, onConsoleError: msg => errors.push(msg) });
    const route = task => `#/work/${run.work_id}/${run.id}/${task.id}`;
    const ready = (expression, label) => waitUntil(page, expression, label, 12_000, errors);
    const detailSelector = task => `document.querySelector('[data-task-detail="${task.id}"]')`;
    let navigation = 0;
    const show = async (task, disposition) => {
      await page.navigate(`${proxy.url}/?verification=${++navigation}${route(task)}`);
      await ready(`!!${detailSelector(task)}?.querySelector('[data-verification="${disposition}"]')`, `${task.key} displays ${disposition}`);
      if (task.key === "pass") {
        const receipt = `document.querySelector('[data-task-card-message="${task.id}"] > button')`;
        const card = `document.querySelector('[data-task-card="${task.id}"]')`;
        await ready(`!!${receipt}`, "actual worker question is visible in lead conversation");
        await page.evaluate(`${receipt}.click()`);
        await ready(`!!${card}`, "task card opened from the worker question");
        await page.evaluate(`${card}.querySelector('button').click()`);
        await ready(`!!${card}?.querySelector('[data-verification="${disposition}"]')`, `task card also displays ${disposition}`);
      }
    };
    const assertStaleRefusal = async (reason, previous, additionalReason) => {
      const detail = await read();
      assert.equal(disposition(detail, passed), "stale");
      assert.equal(byKey(detail, "pass").report.receipt.sha, previous.report.receipt.sha);
      assert.deepEqual(byKey(detail, "pass").report.checks, previous.report.checks);
      await show(passed, "stale");
      const refused = await sendAndWait(directive("task_accept", { task: "pass" }));
      assert.match(JSON.stringify(refused.items), /not verified/);
      assert.match(JSON.stringify(refused.items), reason);
      if (additionalReason) assert.match(JSON.stringify(refused.items), additionalReason);
      assert.equal(byKey(await read(), "pass").status, "passed");
    };
    const reverify = async previous => {
      await sendAndWait(directive("task_verify", { task: "pass" }));
      const detail = await until(read, d => disposition(d, passed) === "current" &&
        byKey(d, "pass").report.checks[0]?.execution_id !== previous.report.checks[0].execution_id, "new verification completed");
      await show(passed, "passed");
      return byKey(detail, "pass");
    };

    await show(passed, "passed");
    const tree = passed.worktree;
    assert.ok(tree);
    writeFileSync(join(tree, "late.txt"), "committed after verification\n");
    gitAt(tree, "add", "late.txt");
    gitAt(tree, "-c", "user.name=Verification E2E", "-c", "user.email=verification@example.invalid", "commit", "-m", "late commit");
    await assertStaleRefusal(/changed after its checks/, passed);
    const recommitted = await reverify(passed);
    assert.equal(recommitted.report.verified_sha, gitAt(tree, "rev-parse", "HEAD"));

    // Changing the checked-in project declaration changes the effective task commands.
    writeFileSync(join(tree, "crossagents.toml"), "[run]\nchecks = ['git grep -q allowed -- pass.txt', { command = 'echo effective-command', level = 'task' }]\n");
    assert.equal(gitAt(tree, "rev-parse", "HEAD"), recommitted.report.verified_sha);
    await assertStaleRefusal(/effective acceptance commands changed/, recommitted, /uncommitted changes since its checks/);
    const rechecked = await reverify(recommitted);
    assert.ok(rechecked.report.receipt.commands.includes("echo effective-command"));

    // The run's inherited reviewer is part of the effective requirement, even when
    // the task has no explicit reviewer. Persist the change without modifying its receipt.
    assert.equal(rechecked.reviewer_template, null);
    const setReviewer = reviewer => {
      const db = new DatabaseSync(join(hub.home, "state.db"));
      try {
        db.exec("PRAGMA busy_timeout=5000; BEGIN IMMEDIATE");
        const { data } = db.prepare("SELECT data FROM runs WHERE id = ?").get(run.id);
        const row = JSON.parse(data);
        const before = row.config.reviewer;
        row.config.reviewer = reviewer;
        db.prepare("UPDATE runs SET data = ? WHERE id = ?").run(JSON.stringify(row), run.id);
        db.exec("COMMIT");
        return before;
      } finally { db.close(); }
    };
    const originalReviewer = setReviewer(worker.id);
    await assertStaleRefusal(/verification receipt is missing or stale/, rechecked);
    setReviewer(originalReviewer);
    const renewed = await reverify(rechecked);

    const plainReply = await sendAndWait(directive("task_accept", { task: "pass" }));
    assert.match(outputOf(plainReply), /"merged":\s*true/);
    const merged = byKey(await read(), "pass");
    assert.equal(merged.status, "merged");
    assert.equal(merged.report.merged_sha, renewed.report.receipt.sha);
    assert.equal(disposition(await read(), merged), "current");
    const failed = byKey(await until(read, d => {
      const task = byKey(d, "fail");
      return task?.status === "passed" && task.report.review_returns === plan[1].spec.max_returns;
    }, "fail is passed after exhausting check returns"), "fail");
    assert.deepEqual(failed.report.checks[0].outcome.root, { kind: "exited", code: 7 });
    assert.match(failed.report.checks[0].output, /failure-evidence/);
    await show(merged, "passed");
    await page.evaluate(`${detailSelector(merged)}.querySelector('[data-testid="verification-history"] > summary').click()`);
    await ready(`!!${detailSelector(merged)}?.querySelector('[data-history-command-domain="local_executor"][data-history-command="timed_out"]') && !!${detailSelector(merged)}?.querySelector('[data-history-command-domain="vendor_tool"][data-history-command="unknown"]') && !!${detailSelector(merged)}?.querySelector('[data-history-check="passed"]')`, "local timeout, vendor unknown, and actual check history");
    const leadMcp = `${detailSelector(merged)}.querySelector('[data-history-mcp-lane="lead"]')`;
    const requestRow = `(${leadMcp})?.querySelector('[data-mcp-request-id="${mcp.key.request_id}"]')`;
    await ready(`!!(${requestRow})`, "lead MCP receipt is listed independently of task commands");
    await page.evaluate(`(${leadMcp}).querySelector('summary').click(); (${requestRow}).querySelector('summary').click()`);
    await ready(`(${requestRow})?.dataset.historyMcpRequest === "succeeded" && !!(${requestRow})?.querySelector('[data-history-mcp-execution="succeeded"][data-mcp-execution-id="${mcp.execution.key.execution_id}"][data-mcp-execution-request-id="${mcp.key.request_id}"]')`, "actual MCP request and execution are separately successful while local command timed out");
    assert.ok(await page.evaluate(`(${requestRow}).innerText.includes("请求成功") && (${requestRow}).innerText.includes("执行成功")`));
    await show(failed, "failed");
    assert.ok(await page.evaluate(`${detailSelector(failed)}.innerText.includes("failure-evidence")`));

    const forceReply = await sendAndWait(directive("task_accept", { task: "fail", force: true, reason: "manual override evidence" }));
    const forceDetail = await read();
    const forced = byKey(forceDetail, "fail");
    const forceDiagnostic = JSON.stringify({ reply: forceReply, task: forced, run: forceDetail.run });
    assert.match(outputOf(forceReply), /"merged":\s*true/, forceDiagnostic);
    assert.match(outputOf(forceReply), /"as":\s*"forced"/, forceDiagnostic);
    assert.equal(forced.status, "merged", forceDiagnostic);
    assert.equal(forced.report.forced, "manual override evidence");
    assert.deepEqual(forced.report.receipt, failed.report.receipt);
    assert.deepEqual(forced.report.checks, failed.report.checks);
    assert.ok(forced.report.merged_sha);
    assert.equal(forced.report.merge_base, forceDetail.run.branch);
    git("merge-base", "--is-ancestor", forced.report.merged_sha, forceDetail.run.branch);
    assert.equal(git("show", `${forceDetail.run.branch}:fail.txt`), "fail");
    await show(forced, "forced");
    assert.ok(await page.evaluate(`${detailSelector(forced)}.innerText.includes("manual override evidence") && ${detailSelector(forced)}.innerText.includes("failure-evidence")`));

    await sendAndWait(directive("run_finish", { summary: "run-level check failed" }));
    const runFailed = await until(read, d => d.run.delivery?.verification === "failed", "actual run check failed");
    assert.equal(runFailed.run.delivery.state, "pending");
    const finished = await call("POST", `${path}/finish`, { summary: "retain the failed round's work" });
    assert.equal(finished.run.status, "failed");
    assert.equal(finished.run.delivery.state, "pending");
    assert.equal(finished.run.delivery.verification, "failed");
    const showDelivery = async (round, state, delivery, verification) => {
      const roundRoute = `#/work/${round.work_id}/${round.id}`;
      await page.navigate(`${proxy.url}/?verification=${++navigation}${roundRoute}`);
      await openTeamPane(page, errors);
      const ending = `Array.from(document.querySelectorAll('[role="status"]')).find(e => e.innerText.includes(${JSON.stringify(state)}) && [...e.querySelectorAll('button')].some(b => b.innerText === "详情"))`;
      await ready(`!!(${ending})`, `round shows ${state}`);
      await page.evaluate(`[...(${ending}).querySelectorAll('button')].find(b => b.innerText === "详情").click()`);
      await ready(`document.body.innerText.includes(${JSON.stringify(delivery)}) && document.body.innerText.includes(${JSON.stringify(verification)})`, `round shows ${delivery} and ${verification}`);
    };
    await showDelivery(run, "执行失败", "改动待合并到 main", "当前版本检查失败");
    const landed = await call("POST", `${path}/land`, { mode: "squash" });
    assert.equal(landed.run.status, "failed");
    assert.equal(landed.run.delivery.state, "squashed");
    assert.equal(landed.run.delivery.verification, "stale");
    assert.equal(landed.run.delivery.version, git("rev-parse", "HEAD"));
    assert.notEqual(landed.run.delivery.version, landed.run.checks_commit);
    await showDelivery(run, "执行失败", "已压缩合并到 main", "旧版本有检查记录，当前版本未验证");

    // A pre-receipt historical row has only unreliable legacy fields. Read it through the real Hub's
    // deserializer and then the same UI, rather than stubbing a modern unknown result in the browser.
    const old = { ...merged, id: randomUUID(), key: "historical", title: "Historical check", report: { ...merged.report, receipt: null, passed_on: null,
      checks: [{ command: "old check", passed: true, exit_code: 0, output: "historical evidence" }] } };
    const disconnectedKey = { agent_id: old.assignee ?? worker.id, session_instance_id: null, request_id: randomUUID() };
    const disconnectedExecution = { request: disconnectedKey, execution_id: randomUUID() };
    const db = new DatabaseSync(join(hub.home, "state.db"));
    try {
      db.exec("PRAGMA busy_timeout=5000; BEGIN IMMEDIATE");
      db.prepare("INSERT INTO tasks (id, run_id, status, created_at, updated_at, data) VALUES (?, ?, ?, ?, ?, ?)")
        .run(old.id, run.id, old.status, old.created_at, old.updated_at, JSON.stringify(old));

      // Store pre-receipt command events verbatim, including misleading success fields.
      const legacyWorker = old.assignee ?? worker.id;
      const legacyMessage = randomUUID();
      const insert = db.prepare("INSERT INTO events (id, ts, schema, type, data, agent_id, message_id) VALUES (?, ?, 1, ?, ?, ?, ?)");
      const append = (type, data, agent) => insert.run(randomUUID(), new Date().toISOString(), type, JSON.stringify(data), agent, null);
      append("task.status_changed", { run_id: run.id, id: old.id, key: old.key, from: "pending", to: "running", assignee: legacyWorker }, legacyWorker);
      append("agent.turn_started", { id: legacyWorker, message_id: legacyMessage }, legacyWorker);
      append("agent.tool_call", { id: legacyWorker, tool_call_id: "historical-tool", title: "old vendor command", kind: "execute", status: "completed" }, legacyWorker);
      append("agent.tool_detail", { id: legacyWorker, tool_call_id: "historical-tool", detail: { changes: [], exit_code: 0, output: "old vendor output" } }, legacyWorker);
      append("agent.turn_completed", { id: legacyWorker, message_id: legacyMessage, stop_reason: "end_turn" }, legacyWorker);
      append("task.command", { run_id: run.id, id: old.id, key: old.key, by: run.planner, command: "old local command", exit_code: 0, duration_ms: 15 }, run.planner);
      append("agent.tool_used", { id: legacyWorker, tool: "legacy_mcp", ok: true }, legacyWorker);
      append("agent.mcp_request", { key: disconnectedKey, tool: "whoami", lifecycle: { state: "pending" } }, legacyWorker);
      append("agent.mcp_execution", { key: disconnectedExecution, tool: "whoami", lifecycle: { state: "running" } }, legacyWorker);
      append("agent.mcp_caller_disconnected", { key: disconnectedKey }, legacyWorker);
      append("agent.mcp_execution", { key: disconnectedExecution, tool: "whoami", lifecycle: { state: "terminal", outcome: { kind: "succeeded", evidence: { source: "mcp_result" } } } }, legacyWorker);
      append("agent.mcp_request", { key: disconnectedKey, tool: "whoami", lifecycle: { state: "terminal", outcome: { kind: "unknown", evidence: { source: "mcp_transport_lost" } } } }, legacyWorker);
      db.exec("COMMIT");
    } finally { db.close(); }
    const persisted = byKey(await read(), old.key);
    assert.equal(persisted.report.checks[0].outcome.kind, "unknown");
    assert.equal(persisted.report.checks[0].execution_id, null);
    const oldTrace = (await readTrace()).tasks.find(task => task.task_id === old.id).lane.commands;
    assert.deepEqual(oldTrace.map(c => c.evidence), [{ kind: "unknown", checker: false }, { kind: "unknown", checker: true }]);
    assert.equal(oldTrace[0].output_tail, "old vendor output");
    // Reload to invalidate the shared run-detail cache after the historical fixture insertion.
    await page.navigate(`${proxy.url}/?history=1${route(old)}`);
    await ready(`!!${detailSelector(old)}?.querySelector('[data-verification="unknown"]')`, "historical purported pass is unknown");
    assert.ok(await page.evaluate(`${detailSelector(old)}.innerText.includes("历史结果未知") && ${detailSelector(old)}.innerText.includes("historical evidence")`));
    await page.evaluate(`${detailSelector(old)}.querySelector('[data-testid="verification-history"] > summary').click()`);
    await ready(`${detailSelector(old)}?.querySelectorAll('[data-history-command-domain="unknown"][data-history-command="unknown"]').length === 2`, "legacy vendor and local command history are both unknown");
    assert.ok(await page.evaluate(`Array.from(${detailSelector(old)}.querySelectorAll('[data-history-command-domain="unknown"] summary')).every(e => e.innerText.includes("历史结果未知"))`));
    const taskMcp = `${detailSelector(old)}.querySelector('[data-history-mcp-lane="task"]')`;
    const disconnectedRow = `(${taskMcp})?.querySelector('[data-mcp-request-id="${disconnectedKey.request_id}"]')`;
    await ready(`!!(${disconnectedRow})`, "persisted MCP task lane uses its own request identity");
    await page.evaluate(`(${taskMcp}).querySelector('summary').click(); (${disconnectedRow}).querySelector('summary').click()`);
    await ready(`(${disconnectedRow})?.dataset.historyMcpRequest === "unknown" && (${disconnectedRow})?.dataset.mcpCallerDisconnected === "true" && !!(${disconnectedRow})?.querySelector('[data-history-mcp-execution="succeeded"][data-mcp-execution-id="${disconnectedExecution.execution_id}"][data-mcp-execution-request-id="${disconnectedKey.request_id}"]')`, "unknown disconnected request retains confirmed handler success");
    assert.ok(await page.evaluate(`(${disconnectedRow}).innerText.includes("调用方已断开") && (${disconnectedRow}).innerText.includes("执行成功")`));
    const legacyRow = `Array.from((${taskMcp}).querySelectorAll('[data-history-mcp-request="unknown"]')).find(e => e.querySelector('summary').textContent.includes("legacy_mcp"))`;
    await ready(`!!(${legacyRow}) && !(${legacyRow}).hasAttribute("data-mcp-request-id") && !(${legacyRow}).querySelector("[data-history-mcp-execution]")`, "boolean-only historical MCP observation has neither identity nor execution");
    await page.evaluate(`(${legacyRow}).querySelector('summary').click()`);
    assert.ok(await page.evaluate(`(${legacyRow}).innerText.includes("历史请求结果未知") && (${legacyRow}).innerText.includes("无执行收据")`));

    // A real successful run check is current on its checked commit, then stale after
    // the actual merge incorporates changes from the advancing main branch.
    const secondRepo = join(hub.home, "delivery-repo");
    mkdirSync(secondRepo);
    const secondGit = (...args) => gitAt(secondRepo, ...args);
    secondGit("init", "-b", "main");
    secondGit("config", "user.name", "Delivery E2E");
    secondGit("config", "user.email", "delivery@example.invalid");
    writeFileSync(join(secondRepo, "crossagents.toml"), "[run]\nchecks = ['git rev-parse --verify HEAD']\n");
    secondGit("add", "crossagents.toml");
    secondGit("commit", "-m", "base");
    const secondLead = await call("POST", "/v1/team-agents", { name: "Delivery Lead", cwd: secondRepo, plugin: "verification", model: "fixture" });
    const secondWorker = await call("POST", "/v1/team-agents", { name: "Delivery Worker", cwd: secondRepo, plugin: "verification", model: "fixture" });
    const secondPlan = [{ key: "checked", title: "Checked delivery", spec: {
      goal: `[write result.txt=checked] ${directive("task_complete", { task_id: "{task_id}", summary: "checked task" })}`,
      acceptance: ["git grep -q checked -- result.txt"],
    } }];
    const second = await call("POST", "/v1/works", {
      request: directive("plan_submit", { tasks: secondPlan }), planner: secondLead.id, worker: secondWorker.id,
      team: [secondWorker.id], lead_place: "worktree",
    });
    const secondPath = `/v1/runs/${second.id}`;
    const secondRead = () => call("GET", secondPath);
    const secondSend = text => call("POST", `/v1/agents/${second.planner}/messages`, { text });
    await until(secondRead, d => d.run.status === "awaiting_approval", "delivery plan awaits approval");
    await call("POST", `${secondPath}/approve`, {});
    await until(secondRead, d => byKey(d, "checked")?.status === "passed", "delivery task checked");
    await secondSend(directive("task_accept", { task: "checked" }));
    await until(secondRead, d => byKey(d, "checked")?.status === "merged", "delivery task accepted");
    await secondSend(directive("run_finish", { summary: "verified delivery" }));
    const checkedDelivery = await until(secondRead, d => d.run.status === "completed" &&
      d.run.delivery?.verification === "verified", "delivery check verified actual run version");
    assert.equal(checkedDelivery.run.delivery.state, "pending");
    assert.equal(checkedDelivery.run.delivery.version, checkedDelivery.run.checks_commit);
    await showDelivery(second, "做完了", "改动待合并到 main", "当前版本已验证");
    writeFileSync(join(secondRepo, "base-advance.txt"), "main advanced\n");
    secondGit("add", "base-advance.txt");
    secondGit("commit", "-m", "main advanced");
    const mergedDelivery = await call("POST", `${secondPath}/land`, { mode: "merge" });
    assert.equal(mergedDelivery.run.delivery.state, "merged");
    assert.equal(mergedDelivery.run.delivery.verification, "stale");
    assert.equal(mergedDelivery.run.delivery.version, secondGit("rev-parse", "HEAD"));
    assert.equal(mergedDelivery.run.checks_commit, checkedDelivery.run.checks_commit);
    assert.notEqual(mergedDelivery.run.delivery.version, mergedDelivery.run.checks_commit);
    await showDelivery(second, "做完了", "已合并到 main", "旧版本有检查记录，当前版本未验证");
    assert.deepEqual(errors, [], "Chrome verification outcome errors");
  } finally {
    await page?.close();
    await proxy?.close();
  }
}
