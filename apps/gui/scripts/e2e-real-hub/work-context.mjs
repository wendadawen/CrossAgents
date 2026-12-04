import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { hubRequest, waitUntil } from "./harness.mjs";
import { verifyTitleEditor } from "./title-editor.mjs";
import { verifyTeamPermission } from "./team-permission.mjs";

export async function createWorkContext(hub) {
  const call = async (method, path, body) => {
    const response = await hubRequest(hub.port, method, path, { token: hub.token, body });
    assert.ok(response.status >= 200 && response.status < 300, `${method} ${path}: ${response.status} ${response.text}`);
    return response.text ? response.json() : undefined;
  };
  const suffix = randomUUID().slice(0, 8);
  const cwd = join(hub.home, `work-context-${suffix}`);
  mkdirSync(cwd);
  const lead = await call("POST", "/v1/team-agents", { name: `Context Lead ${suffix}`, plugin: "claude", cwd });
  const member = await call("POST", "/v1/team-agents", { name: `Context Member ${suffix}`, plugin: "claude", cwd });
  const first = await call("POST", "/v1/works", { request: "Context first round", planner: lead.id, worker: member.id, team: [member.id], lead_place: "in_place" });
  await call("POST", `/v1/runs/${first.id}/cancel`, {});
  const second = await call("POST", `/v1/works/${first.work_id}/rounds`, { request: "Context second round" });
  const tasks = [first, second].map((run, index) => {
    const now = new Date().toISOString();
    return { id: randomUUID(), run_id: run.id, key: `context-${index}`, title: `Context task ${index + 1}`, spec: { goal: "Test work context" }, assignee: member.id, worker_template: member.id, issuer: lead.id, status: index === 0 ? "cancelled" : "pending", attempts: 0, created_at: now, updated_at: now };
  });
  const question = {
    id: randomUUID(), kind: "question", from: member.id, run_id: first.id, task_id: tasks[0].id,
    text: "Historical work context question", status: "answered", answer: "Confirmed",
    created_at: tasks[0].created_at, answered_at: tasks[0].updated_at,
  };
  // Same persistence boundary as command log fixture. The Hub serves these real rows over HTTP.
  const db = new DatabaseSync(join(hub.home, "state.db"));
  try {
    db.exec("PRAGMA busy_timeout=5000; BEGIN IMMEDIATE");
    const insert = db.prepare("INSERT INTO tasks (id, run_id, status, created_at, updated_at, data) VALUES (?, ?, ?, ?, ?, ?)");
    for (const task of tasks) insert.run(task.id, task.run_id, task.status, task.created_at, task.updated_at, JSON.stringify(task));
    db.prepare("INSERT INTO human_items (id, status, created_at, data) VALUES (?, ?, ?, ?)")
      .run(question.id, question.status, question.created_at, JSON.stringify(question));
    db.exec("COMMIT");
  } finally {
    db.close();
  }
  const listed = await call("GET", "/v1/agents");
  assert.equal(listed.agents.find(a => a.id === member.id).team_work_id, first.work_id);
  const detail = await call("GET", `/v1/runs/${second.id}`);
  assert.equal(detail.tasks[0].id, tasks[1].id);
  assert.equal(detail.tasks[0].status, "pending");
  const questions = await call("GET", "/v1/questions?all=true");
  assert.equal(questions.items.find(item => item.id === question.id)?.run_id, first.id);
  return { hub, lead, member, work: first.work_id, first, second, tasks, question };
}

/** The actual GUI sidebar consumes persisted activity and live SSE even with roster HTTP held. */
export async function verifyConversationActivity(page, fixture, solo, proxy, consoleErrors) {
  const { hub, member, work } = fixture;
  const call = async (method, path, body) => {
    const response = await hubRequest(hub.port, method, path, { token: hub.token, body });
    assert.ok(response.status >= 200 && response.status < 300, `${method} ${path}: ${response.status} ${response.text}`);
    return response.json();
  };
  const teamRow = `document.querySelector('[data-row-key="team:${work}"]')`;
  const soloRow = `document.querySelector('[data-row-key="agent:${solo.id}"]')`;
  const timeOf = row => `${row}?.querySelector('time')?.dateTime`;
  const ready = (expr, label) => waitUntil(page, expr, label, 10_000, consoleErrors);
  await page.evaluate(`location.hash = ${JSON.stringify(`#/s/${solo.id}`)}`);
  await ready(`${timeOf(teamRow)} && ${timeOf(soloRow)}`, "Solo and team activity times are visible");

  // The empty/member and team timestamps are obtained from the authoritative persisted list.
  const beforeRoster = await call("GET", "/v1/agents");
  const soloAt = beforeRoster.agents.find(a => a.id === solo.id).last_activity_at;
  assert.ok(soloAt, "The seeded solo transcript must have persisted activity");
  await ready(`Date.parse(${timeOf(soloRow)}) === ${Date.parse(soloAt)}`, "Solo time matches saved transcript activity");
  const teamBefore = await page.evaluate(`Date.parse(${timeOf(teamRow)})`);
  const workPath = `/v1/works/${work}/title`;
  const detail = await call("GET", `/v1/works/${work}`);
  const title = detail.work.title;
  const renamed = `Activity metadata ${randomUUID().slice(0, 5)}`;
  await call("POST", workPath, { title: renamed });
  await ready(`${teamRow}?.innerText.includes(${JSON.stringify(renamed)})`, "Team rename delivered by real SSE");
  assert.equal(await page.evaluate(`Date.parse(${timeOf(teamRow)})`), teamBefore, "Team metadata cannot advance activity");
  await call("POST", workPath, { title });
  await ready(`${teamRow}?.innerText.includes(${JSON.stringify(title)})`, "Team name restored");

  // Hold real roster responses in the browser. No reply is replaced or fabricated, so a
  // timestamp advancing during this gate must come from the existing live Hub SSE stream.
  const holdRoster = () => page.evaluate(`(() => {
    const original = window.fetch;
    let release;
    const gate = new Promise(resolve => { release = resolve; });
    const state = window.__activityRoster = { original, release, calls: 0 };
    window.fetch = async (...args) => {
      const roster = new URL(String(args[0]), location.href).pathname === '/v1/agents' && (args[1]?.method || 'GET') === 'GET';
      if (roster) state.calls++;
      const response = await original.apply(window, args);
      if (roster) await gate;
      return response;
    };
  })()`);
  const releaseRoster = () => page.evaluate(`(() => { window.fetch = window.__activityRoster.original; window.__activityRoster.release(); delete window.__activityRoster; })()`);
  await holdRoster();
  try {
    const sent = await call("POST", `/v1/agents/${member.id}/messages`, { text: "Real Hub activity regression" });
    const db = new DatabaseSync(join(hub.home, "state.db"), { readOnly: true });
    let inputAt;
    try {
      inputAt = db.prepare("SELECT ts FROM events WHERE agent_id = ? AND message_id = ? AND type = 'agent.input'").get(member.id, sent.message_id)?.ts;
    } finally { db.close(); }
    assert.ok(inputAt && Date.parse(inputAt) > teamBefore, "Member input must have a new persisted event timestamp");
    await ready(`Date.parse(${timeOf(teamRow)}) >= ${Date.parse(inputAt)}`, "Member activity advances its team via real SSE while roster HTTP waits");
    assert.equal(await page.evaluate(`Date.parse(${timeOf(soloRow)})`), Date.parse(soloAt), "Member activity must not leak into the solo list row");
  } finally {
    await releaseRoster();
  }
  const roster = await call("GET", "/v1/agents");
  const active = roster.agents.filter(a => a.session_domain === "team" && a.team_work_id === work && a.last_activity_at);
  const expected = Math.max(...active.map(a => Date.parse(a.last_activity_at)));
  await ready(`Date.parse(${timeOf(teamRow)}) >= ${expected}`, "Roster revalidation preserves latest team activity");

  // Simulate an interrupted connection while the member is streaming. Seed events at the
  // real SQLite boundary, as the transcript fixtures do. Hub's real reconnect SSE must
  // replay them, including an older clock in a newer event sequence.
  const latest = Math.max(Date.now(), expected) + 60_000;
  await holdRoster();
  try {
    proxy.disconnectEventStreams();
    const db = new DatabaseSync(join(hub.home, "state.db"));
    try {
      db.exec("PRAGMA busy_timeout=5000; BEGIN IMMEDIATE");
      const insert = db.prepare("INSERT INTO events (id, ts, schema, type, data, agent_id) VALUES (?, ?, 1, 'agent.output', ?, ?)");
      for (let i = 0; i < 20; i++) {
        const ts = new Date(latest - (i === 19 ? 10 : 18 - i)).toISOString().replace("Z", "+00:00");
        insert.run(randomUUID(), ts, JSON.stringify({ id: member.id, stream: "text", text: "delta" }), member.id);
      }
      db.exec("COMMIT");
    } finally { db.close(); }
    await ready(`Date.parse(${timeOf(teamRow)}) === ${latest}`, "Reconnected SSE replays streaming activity monotonically while roster HTTP waits");
    assert.equal(await page.evaluate(`Date.parse(${timeOf(soloRow)})`), Date.parse(soloAt), "Replayed member activity cannot change the solo clock");
    assert.ok(await page.evaluate("window.__activityRoster.calls <= 2"), "Streaming replay must not produce a roster request storm");
  } finally {
    await releaseRoster();
  }
  const reloaded = await call("GET", "/v1/agents");
  assert.equal(Date.parse(reloaded.agents.find(a => a.id === member.id).last_activity_at), latest);
  await ready(`Date.parse(${timeOf(teamRow)}) === ${latest}`, "Persisted and replayed clocks agree");
  console.log("[PASS] Real-Hub conversation activity — persisted solo clock, metadata isolation, live/replayed member SSE and roster revalidation");
}

export async function verifyWorkContext(page, fixture, solo, narrow, consoleErrors = []) {
  const { lead, member, work, first, second, tasks, question } = fixture;
  const open = async (hash) => {
    await page.evaluate(`location.hash = ${JSON.stringify(hash)}`);
    await waitUntil(page, `!!document.querySelector('.ca-chat-head')`, `Conversation ${hash} loaded`, 10_000, consoleErrors);
  };
  const task = async (title, close = true) => {
    await waitUntil(page, `!!document.querySelector('button[aria-label^="上下文"], button[aria-label^="收起上下文"]')`, "Team session exposes progress", 10_000, consoleErrors);
    // Other E2E steps may leave the tools dock open. The progress rail can dock once it closes.
    await page.evaluate(`(() => { const button = document.querySelector('button[aria-label="工具与浏览器"][aria-pressed="true"]'); button?.click(); })()`);
    await page.evaluate(`if (!document.querySelector('aside[aria-label="上下文"]')) document.querySelector('button[aria-label^="上下文"]')?.click()`);
    await waitUntil(page, `!!document.querySelector('ul[aria-label="任务"]') && document.querySelector('ul[aria-label="任务"]').innerText.includes(${JSON.stringify(title)})`, `Hub task ${title} shown in member session rail`, 10_000, consoleErrors);
    if (close) await page.evaluate(`document.querySelector('.rail-drawer button[aria-label="收起侧栏"]')?.click()`);
  };
  await open(`#/s/${member.id}`); // same destination as a system notice or member link
  await task(tasks[1].title, false);
  await waitUntil(page, `!!document.querySelector('[data-row-key="team:${work}"] [aria-current="page"]')`, "Member session highlights its work group", 10_000, consoleErrors);
  await page.evaluate(`document.querySelector('[title="这个团队的每一轮"]').click()`);
  await waitUntil(page, `!!document.querySelector('.ca-round-menu')`, "Round menu opened", 10_000, consoleErrors);
  await page.evaluate(`[...document.querySelectorAll('.ca-round-menu [role=option]')].find(button => button.innerText.includes('第 1 轮')).click()`);
  await waitUntil(page, `location.hash === ${JSON.stringify(`#/s/${member.id}/round/${first.id}`)}`, "Round picker stays in member session", 10_000, consoleErrors);
  await task(tasks[0].title);
  await page.send("Page.reload");
  await task(tasks[0].title);
  await open(`#/s/${member.id}/questions/${question.id}`);
  await waitUntil(page, `location.hash === ${JSON.stringify(`#/s/${member.id}/round/${first.id}`)}`, "Handled question keeps its historical round", 10_000, consoleErrors);
  await task(tasks[0].title);
  await open(`#/work/${work}/${first.id}/${tasks[0].id}`);
  await waitUntil(page, `document.querySelectorAll('aside[aria-label="上下文"]').length === 1 && !!document.querySelector('[data-task-detail="${tasks[0].id}"]')`, "Task deep link opens the single context sidebar", 10_000, consoleErrors);
  assert.equal(await page.evaluate(`document.querySelector('[data-task-detail="${tasks[0].id}"]').innerText.includes(${JSON.stringify(tasks[0].title)})`), true);
  await page.evaluate(`Array.from(document.querySelectorAll('[data-task-detail] button')).find(button => button.innerText === '返回任务列表').click()`);
  await waitUntil(page, `location.hash === ${JSON.stringify(`#/work/${work}/${first.id}`)} && !document.querySelector('[data-task-detail]')`, "Task selection clears without a tool tab", 10_000, consoleErrors);
  await task(tasks[0].title);
  await open(`#/s/${member.id}/round/${first.id}/${tasks[0].id}`);
  await waitUntil(page, `!!document.querySelector('[data-task-detail="${tasks[0].id}"]')`, "Member task deep link stays in its conversation", 10_000, consoleErrors);
  await page.evaluate(`Array.from(document.querySelectorAll('[data-task-detail] button')).find(button => button.innerText === '返回任务列表').click()`);
  await waitUntil(page, `location.hash === ${JSON.stringify(`#/s/${member.id}/round/${first.id}`)}`, "Task detail returns to selected member round", 10_000, consoleErrors);
  await task(tasks[0].title);
  await open(`#/s/${member.id}/segment/${tasks[0].id}`);
  await task(tasks[0].title);
  await open(`#/s/${member.id}/segment/${tasks[1].id}/${second.id}`);
  await task(tasks[1].title);
  await open(`#/work/${work}/${first.id}`);
  await task(tasks[0].title, false);
  const memberLink = `aside[aria-label="上下文"] a[href="#/s/${member.id}/round/${first.id}"]`;
  await waitUntil(page, `!!document.querySelector(${JSON.stringify(memberLink)})`, "Historical team member link keeps the round", 10_000, consoleErrors);
  await page.evaluate(`document.querySelector(${JSON.stringify(memberLink)}).click()`);
  await waitUntil(page, `location.hash === ${JSON.stringify(`#/s/${member.id}/round/${first.id}`)}`, "Member link navigates to historical round", 10_000, consoleErrors);
  await task(tasks[0].title);
  await open(`#/work/${work}/${second.id}`);
  await task(tasks[1].title);
  await open(`#/s/${lead.id}`);
  await task(tasks[1].title);
  await open(`#/s/${member.id}/round/${first.id}`);
  await task(tasks[0].title);
  const groupLink = `[data-row-key="team:${work}"] a[href="#/work/${work}"]`;
  await waitUntil(page, `!!document.querySelector(${JSON.stringify(groupLink)})`, "Work group sidebar link", 10_000, consoleErrors);
  await page.evaluate(`document.querySelector(${JSON.stringify(groupLink)}).click()`);
  await waitUntil(page, `location.hash === ${JSON.stringify(`#/work/${work}`)}`, "Sidebar enters the work group", 10_000, consoleErrors);
  await task(tasks[1].title);
  await page.evaluate(`document.querySelector('button[aria-label="工具与浏览器"]').click()`);
  await waitUntil(page, `!!document.querySelector('.tool-column')`, "Context tools open", 10_000, consoleErrors);
  const toolLabels = await page.evaluate(`Array.from(document.querySelectorAll('.tool-head button')).map(button => button.innerText.trim() || button.title)`);
  assert.ok(toolLabels.some(label => label.includes("提交图")), "Commit graph is reachable from the tool dock");
  assert.ok(!toolLabels.includes("任务") && !toolLabels.includes("改动"), "Obsolete tool tabs are absent");
  assert.equal(await page.evaluate(`document.querySelectorAll('aside[aria-label="上下文"]').length`), 0, "Opening tools folds context sidebar");
  await page.evaluate(`document.querySelector('button[aria-label="收起工具列"]').click()`);
  await page.evaluate(`location.hash = ${JSON.stringify(`#/s/${member.id}/round/${first.id}`)}; location.hash = ${JSON.stringify(`#/s/${solo.id}`)}`);
  await waitUntil(page, `document.querySelector('.ca-chat-title')?.innerText === ${JSON.stringify(solo.topic || "新对话")} && !document.querySelector('button[aria-label^="上下文"], button[aria-label^="收起上下文"], aside[aria-label="上下文"]')`, "Solo has no team progress after rapid navigation", 10_000, consoleErrors);
  console.log(`[PASS] Real-Hub ${narrow ? "narrow" : "wide"} work context — member, round selection, reload, links and isolated solo`);
  await verifyTitleEditor(page, fixture, solo, narrow, consoleErrors);
  await verifyTeamPermission(page, fixture.hub, narrow, consoleErrors);
}
