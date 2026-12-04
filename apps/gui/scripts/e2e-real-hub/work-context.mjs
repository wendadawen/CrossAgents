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
