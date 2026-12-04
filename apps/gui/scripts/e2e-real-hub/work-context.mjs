import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { activeDocumentStream, eventDocument, hubRequest, openTeamPane, TEAM_PANE, TEAM_TAB, TOOL_CONTROL, waitForEventWire, waitUntil } from "./harness.mjs";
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
  const waitingQuestion = {
    id: randomUUID(), kind: "question", from: member.id, run_id: second.id,
    text: "Open team question", options: ["确认本轮"], status: "open", created_at: tasks[1].created_at,
  };
  // Same persistence boundary as command log fixture. The Hub serves these real rows over HTTP.
  const db = new DatabaseSync(join(hub.home, "state.db"));
  try {
    db.exec("PRAGMA busy_timeout=5000; BEGIN IMMEDIATE");
    const insert = db.prepare("INSERT INTO tasks (id, run_id, status, created_at, updated_at, data) VALUES (?, ?, ?, ?, ?, ?)");
    for (const task of tasks) insert.run(task.id, task.run_id, task.status, task.created_at, task.updated_at, JSON.stringify(task));
    const insertQuestion = db.prepare("INSERT INTO human_items (id, status, created_at, data) VALUES (?, ?, ?, ?)");
    for (const item of [question, waitingQuestion]) insertQuestion.run(item.id, item.status, item.created_at, JSON.stringify(item));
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
  assert.equal(questions.items.find(item => item.id === waitingQuestion.id)?.status, "open");
  return { hub, lead, member, work: first.work_id, first, second, tasks, question, waitingQuestion };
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
  const documentId = await eventDocument(page);
  const wire = (predicate, label) => waitForEventWire(proxy, predicate, label);
  const currentStream = () => {
    const otherDocuments = proxy.eventStreams.filter(stream => stream.documentId !== documentId && stream.state !== "closed");
    assert.deepEqual(otherDocuments.map(({ id, documentId, referer, state }) => ({ id, documentId, referer, state })), [], "Previous documents must not retain or reopen SSE after navigation");
    return activeDocumentStream(proxy, documentId);
  };
  // A Work can appear from SSE before the shared roster's debounced HTTP refresh.
  // Member-route selection uses the persisted roster identity and proves it has arrived.
  await page.evaluate(`location.hash = ${JSON.stringify(`#/s/${member.id}`)}`);
  await ready(`!!${teamRow}?.querySelector('[aria-current="page"]')`, "Member roster is loaded and resolves its team row");
  await page.evaluate(`location.hash = ${JSON.stringify(`#/s/${solo.id}`)}`);
  await ready(`!!${soloRow}?.querySelector('[aria-current="page"]') && ${timeOf(teamRow)} && ${timeOf(soloRow)}`, "Solo is selected and both activity times are visible");

  const workPath = `/v1/works/${work}/title`;
  const detail = await call("GET", `/v1/works/${work}`);
  const title = detail.work.title;
  const beforeRoster = await call("GET", "/v1/agents");
  const soloAt = beforeRoster.agents.find(a => a.id === solo.id).last_activity_at;
  assert.ok(soloAt, "The seeded solo transcript must have persisted activity");
  const teamMembers = beforeRoster.agents.filter(a => a.session_domain === "team" && a.team_work_id === work);
  assert.ok(teamMembers.some(a => a.id === member.id), "Hub roster contains the tested team member");
  const teamClock = agents => Math.max(...agents.filter(a => a.session_domain === "team" && a.team_work_id === work && a.last_activity_at).map(a => Date.parse(a.last_activity_at)));
  const savedClock = teamClock(beforeRoster.agents);
  const teamBefore = Number.isFinite(savedClock) ? savedClock : Date.parse(detail.work.created_at);
  await ready(`${timeOf(soloRow)} === ${JSON.stringify(soloAt)}`, "Solo time matches saved transcript activity");
  await ready(`Date.parse(${timeOf(teamRow)}) === ${teamBefore}`, "Team time matches its persisted member activity");
  // The plain-browser desktop harness has no native host bridge. Its host pill says 未连接
  // even when the actual same-origin SSE stream and API handshake are working.
  const live = await wire(currentStream, "Current browser document has one open real Hub SSE stream");
  const renamed = `Activity metadata ${randomUUID().slice(0, 5)}`;
  await call("POST", workPath, { title: renamed });
  await ready(`${teamRow}?.innerText.includes(${JSON.stringify(renamed)})`, "Team rename delivered by real SSE");
  assert.equal(await page.evaluate(`Date.parse(${timeOf(teamRow)})`), teamBefore, "Team metadata cannot advance activity");

  // The proxy holds the genuine roster responses, including already-started requests.
  // Restoring the title triggers a stale roster read before the live member input.
  const liveGate = proxy.holdAgentRoster(documentId);
  let confirmedLiveSeq;
  try {
    await call("POST", workPath, { title });
    await ready(`${teamRow}?.innerText.includes(${JSON.stringify(title)})`, "Team name restored while roster waits");
    const stale = await wire(() => liveGate.responses.find(response => response.status === 200), "Real roster HTTP is held before member input");
    const staleMember = JSON.parse(stale.body).agents.find(a => a.id === member.id);
    assert.equal(staleMember?.session_domain, "team");
    assert.equal(staleMember?.team_work_id, work);
    const sent = await call("POST", `/v1/agents/${member.id}/messages`, { text: "Real Hub activity regression" });
    const db = new DatabaseSync(join(hub.home, "state.db"), { readOnly: true });
    let input;
    try {
      input = db.prepare("SELECT seq, ts FROM events WHERE agent_id = ? AND message_id = ? AND type = 'agent.input'").get(member.id, sent.message_id);
    } finally { db.close(); }
    assert.ok(input && Date.parse(input.ts) > teamBefore, "Member input must have a new persisted event timestamp");
    assert.ok(!staleMember.last_activity_at || Date.parse(staleMember.last_activity_at) < Date.parse(input.ts), "Held roster predates the persisted input");
    const delivered = await wire(() => live.events.find(event => event.seq === input.seq), "Persisted member input forwarded to the same live browser SSE stream");
    assert.equal(delivered.type, "agent.input");
    assert.equal(delivered.agent, member.id);
    assert.equal(delivered.message, sent.message_id);
    assert.equal(delivered.ts, input.ts.replace(/\+00:00$/, "Z"));
    assert.equal(currentStream(), live, "The member input was delivered through the current document's existing connection");
    console.log(`[Real-Hub activity] Document ${documentId} stream #${live.id} live SSE seq=${input.seq} ts=${delivered.ts}; cached team=${teamBefore}; held roster member=${staleMember.last_activity_at}`);
    await ready(`Date.parse(${timeOf(teamRow)}) >= ${Date.parse(input.ts)}`, "Member activity advances its team via real SSE while roster HTTP waits");
    confirmedLiveSeq = input.seq;
    assert.equal(await page.evaluate(timeOf(soloRow)), soloAt, "Member activity must not leak into the solo list row");
  } finally {
    liveGate.release();
  }
  const roster = await call("GET", "/v1/agents");
  const expected = teamClock(roster.agents);
  await ready(`Date.parse(${timeOf(teamRow)}) >= ${expected}`, "Roster revalidation preserves latest team activity");

  // Simulate an interrupted connection while the member is streaming. Seed events at the
  // real SQLite boundary, as the transcript fixtures do. Hub's real reconnect SSE must
  // replay them, including an older clock in a newer event sequence.
  const latest = Math.max(Date.now(), expected) + 60_000;
  const replayBase = new Date(latest).toISOString().slice(0, -1);
  const replayTime = i => `${replayBase}${String(i).padStart(6, "0")}Z`;
  const latestAt = replayTime(19);
  assert.equal(await eventDocument(page), documentId, "The page must still be the document that received live input");
  const replayGate = proxy.holdAgentRoster(documentId);
  const replayed = [];
  const replayedTitle = `Activity replay ${randomUUID().slice(0, 5)}`;
  try {
    assert.equal(currentStream(), live, "Interrupt exactly the current document's confirmed live SSE connection");
    const cursor = live.events.at(-1).seq;
    proxy.disconnectEventStream(live);
    const db = new DatabaseSync(join(hub.home, "state.db"));
    try {
      db.exec("PRAGMA busy_timeout=5000; BEGIN IMMEDIATE");
      const insert = db.prepare("INSERT INTO events (id, ts, schema, type, data, agent_id) VALUES (?, ?, 1, 'agent.output', ?, ?)");
      for (let i = 0; i < 20; i++) {
        // All deltas share a millisecond; the final sequence carries the earliest instant.
        const ts = replayTime(i === 19 ? 1 : i + 1);
        const seq = Number(insert.run(randomUUID(), ts.replace("Z", "+00:00"), JSON.stringify({ id: member.id, stream: "text", text: "delta" }), member.id).lastInsertRowid);
        replayed.push({ seq, ts });
      }
      db.exec("COMMIT");
    } finally { db.close(); }
    // The real title event follows all inserted deltas. Its rendered title is also a
    // dispatch barrier, ensuring the final, older-clock delta has been processed.
    await call("POST", workPath, { title: replayedTitle });
    const replaySeqs = replayed.map(event => event.seq);
    const resumed = await wire(() => {
      const stream = currentStream();
      return live.state === "closed" && stream && stream !== live && stream.events.some(event => event.seq === replaySeqs.at(-1)) && stream;
    }, "The same document reconnects and receives the persisted replay including its final delta");
    const since = Number(new URL(resumed.url, proxy.url).searchParams.get("since"));
    assert.ok(since >= confirmedLiveSeq && since <= cursor && since < replaySeqs[0], `Reconnect cursor ${since} must follow the confirmed input ${confirmedLiveSeq} and precede the replay`);
    assert.equal(resumed.lastEventId, String(since));
    assert.deepEqual(resumed.events.filter(event => replaySeqs.includes(event.seq)).map(event => [event.seq, event.type, event.agent, event.ts]), replayed.map(({ seq, ts }) => [seq, "agent.output", member.id, ts]));
    await wire(() => replayGate.responses.find(response => response.status === 200 && JSON.parse(response.body).agents.find(a => a.id === member.id)?.last_activity_at === latestAt), "Reconnected roster HTTP is held with persisted streaming activity");
    console.log(`[Real-Hub activity] Document ${documentId} stream #${live.id} -> #${resumed.id} reconnected since=${since}; replayed seq=${replaySeqs[0]}..${replaySeqs.at(-1)}; held roster member=${latestAt}`);
    await ready(`${teamRow}?.innerText.includes(${JSON.stringify(replayedTitle)})`, "Replayed title confirms the final older-clock delta was processed");
    await ready(`${timeOf(teamRow)} === ${JSON.stringify(latestAt)}`, "Reconnected SSE replays streaming activity at nanosecond precision while roster HTTP waits");
    assert.equal(await page.evaluate(timeOf(soloRow)), soloAt, "Replayed member activity cannot change the solo clock");
    assert.equal(await eventDocument(page), documentId, "Replay was rendered in the original activity document");
    assert.equal(currentStream(), resumed, "The replay connection remains the document's only live SSE connection");
    assert.ok(replayGate.calls <= 2, `Streaming replay must not produce a roster request storm (${replayGate.calls} calls)`);
  } finally {
    replayGate.release();
  }
  await call("POST", workPath, { title });
  await ready(`${teamRow}?.innerText.includes(${JSON.stringify(title)})`, "Team name restored after replay");
  const reloaded = await call("GET", "/v1/agents");
  assert.equal(reloaded.agents.find(a => a.id === member.id).last_activity_at, latestAt);
  await ready(`${timeOf(teamRow)} === ${JSON.stringify(latestAt)}`, "Persisted and replayed clocks agree to the nanosecond");
  console.log("[PASS] Real-Hub conversation activity — persisted solo clock, metadata isolation, live/replayed member SSE and roster revalidation");
}

export async function verifyWorkContext(page, fixture, solo, narrow, consoleErrors = []) {
  const { hub, lead, member, work, first, second, tasks, question, waitingQuestion } = fixture;
  const open = async (hash) => {
    await page.evaluate(`location.hash = ${JSON.stringify(hash)}`);
    await waitUntil(page, `!!document.querySelector('.ca-chat-head')`, `Conversation ${hash} loaded`, 10_000, consoleErrors);
  };
  const task = async (title, close = true) => {
    await openTeamPane(page, consoleErrors);
    const taskList = `${TEAM_PANE} ul[aria-label="任务"]`;
    await waitUntil(page, `document.querySelector(${JSON.stringify(taskList)})?.innerText.includes(${JSON.stringify(title)})`, `Hub task ${title} shown in the selected team tab`, 10_000, consoleErrors);
    assert.equal(await page.evaluate(`document.querySelectorAll('.frame-panel .tool-column').length`), 1);
    assert.equal(await page.evaluate(`document.querySelectorAll('.ca-chat-head button.view-toggle').length`), 1);
    assert.equal(await page.evaluate(`document.querySelectorAll('aside.rail, .rail-drawer').length`), 0);
    if (close && narrow) await page.evaluate(`document.querySelector('.tool-column button[aria-label="收起工具列"]')?.click()`);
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
  await openTeamPane(page, consoleErrors);
  await page.evaluate(`document.querySelector('.frame-panel [data-tab="files"] [role="tab"]').click()`);
  await waitUntil(page, `!!document.querySelector('.frame-panel section[aria-label="文件"]')`, "Files tab selected before the task deep link", 10_000, consoleErrors);
  await open(`#/work/${work}/${first.id}/${tasks[0].id}`);
  await waitUntil(page, `document.querySelectorAll('.tool-column section[aria-label="团队"]').length === 1 && !!document.querySelector('[data-task-detail="${tasks[0].id}"]')`, "Task deep link opens the single team tool tab", 10_000, consoleErrors);
  assert.equal(await page.evaluate(`document.querySelector('[data-task-detail="${tasks[0].id}"]').innerText.includes(${JSON.stringify(tasks[0].title)})`), true);
  await page.evaluate(`document.querySelector('.frame-panel button[aria-label="收起工具列"]').click()`);
  await waitUntil(page, `location.hash === ${JSON.stringify(`#/work/${work}/${first.id}`)} && !document.querySelector('.frame-panel .tool-column')`, "Closing a deep link returns to its round", 10_000, consoleErrors);
  await open(`#/work/${work}/${first.id}/${tasks[0].id}`);
  await waitUntil(page, `!!document.querySelector('[data-task-detail="${tasks[0].id}"]')`, "Reopening the same task works", 10_000, consoleErrors);
  await page.evaluate(`Array.from(document.querySelectorAll('[data-task-detail] button')).find(button => button.innerText === '返回任务列表').click()`);
  await waitUntil(page, `location.hash === ${JSON.stringify(`#/work/${work}/${first.id}`)} && !document.querySelector('[data-task-detail]')`, "Task selection clears while staying in the team tab", 10_000, consoleErrors);
  await task(tasks[0].title);
  await open(`#/s/${member.id}/round/${first.id}/${tasks[0].id}`);
  await waitUntil(page, `!!document.querySelector('[data-task-detail="${tasks[0].id}"]')`, "Member task deep link stays in its conversation", 10_000, consoleErrors);
  await page.evaluate(`Array.from(document.querySelectorAll('[data-task-detail] button')).find(button => button.innerText === '返回任务列表').click()`);
  await waitUntil(page, `location.hash === ${JSON.stringify(`#/s/${member.id}/round/${first.id}`)}`, "Task detail returns to selected member round", 10_000, consoleErrors);
  await task(tasks[0].title);
  await open(`#/s/${member.id}/questions/${waitingQuestion.id}`);
  const questionCard = `${TEAM_PANE} [data-context-question="${waitingQuestion.id}"]`;
  const focusedQuestion = `document.querySelector(${JSON.stringify(questionCard)})`;
  await waitUntil(page, `!!${focusedQuestion} && ${focusedQuestion}.contains(document.activeElement) && !document.querySelector('.dock-asks [data-question="${waitingQuestion.id}"]')`, "Open question deep link selects and focuses the single team pane", 10_000, consoleErrors);
  await page.evaluate(`Array.from(${focusedQuestion}.querySelectorAll('button')).find(button => button.innerText === '确认本轮').click()`);
  await waitUntil(page, `location.hash === ${JSON.stringify(`#/s/${member.id}/round/${second.id}`)} && !${focusedQuestion}`, "Answer returns to the same member round", 10_000, consoleErrors);
  const answered = await hubRequest(hub.port, "GET", "/v1/questions?all=true", { token: hub.token });
  assert.equal(answered.status, 200);
  assert.equal(answered.json().items.find(item => item.id === waitingQuestion.id)?.answer, "确认本轮");
  await open(`#/s/${member.id}/segment/${tasks[0].id}`);
  await task(tasks[0].title);
  await open(`#/s/${member.id}/segment/${tasks[1].id}/${second.id}`);
  await task(tasks[1].title);
  await open(`#/work/${work}/${first.id}`);
  await task(tasks[0].title, false);
  const memberLink = `.tool-column section[aria-label="团队"] a[href="#/s/${member.id}/round/${first.id}"]`;
  await waitUntil(page, `!!document.querySelector(${JSON.stringify(memberLink)})`, "Historical team member link keeps the round", 10_000, consoleErrors);
  await page.evaluate(`document.querySelector(${JSON.stringify(memberLink)}).click()`);
  await waitUntil(page, `location.hash === ${JSON.stringify(`#/s/${member.id}/round/${first.id}`)}`, "Member link navigates to historical round", 10_000, consoleErrors);
  await waitUntil(page, `document.querySelector(${JSON.stringify(TEAM_TAB)})?.getAttribute('aria-selected') === 'true'`, "Team-to-member route preserves the open team tab", 10_000, consoleErrors);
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
  await openTeamPane(page, consoleErrors);
  const tools = `document.querySelector(${JSON.stringify(TOOL_CONTROL)})`;
  const teamTab = `document.querySelector(${JSON.stringify(TEAM_TAB)})`;
  const toolLabels = await page.evaluate(`Array.from(document.querySelectorAll('.frame-panel [role="tab"]')).map(button => button.innerText.trim())`);
  for (const label of ["团队", "文件", "提交图", "后台"]) assert.ok(toolLabels.includes(label), `Missing shared tool tab ${label}`);
  assert.ok(!toolLabels.includes("任务") && !toolLabels.includes("改动"), "Obsolete tool tabs are absent");

  // A verifying task projects real working activity in the Hub, without requiring a live
  // model account. Reload the shared resources before checking the active header and pane.
  const verifying = { ...tasks[1], id: randomUUID(), key: "active-status", title: "Active verification", status: "verifying" };
  const db = new DatabaseSync(join(hub.home, "state.db"));
  try {
    db.exec("PRAGMA busy_timeout=5000");
    db.prepare("INSERT INTO tasks (id, run_id, status, created_at, updated_at, data) VALUES (?, ?, ?, ?, ?, ?)").run(
      verifying.id, verifying.run_id, verifying.status, verifying.created_at, verifying.updated_at, JSON.stringify(verifying));
  } finally { db.close(); }
  const projected = await hubRequest(hub.port, "GET", `/v1/runs/${second.id}`, { token: hub.token });
  assert.equal(projected.status, 200);
  assert.equal(projected.json().activity, "working", "Real Hub must project working round activity");
  assert.equal(projected.json().task_activity[verifying.id], "working");
  await page.send("Page.reload");
  await openTeamPane(page, consoleErrors);
  await waitUntil(page, `!!document.querySelector('.ca-chat-head [role="img"][aria-label="在做"]') && !!document.querySelector(${JSON.stringify(`${TEAM_PANE} [role="img"][aria-label="在做"]`)})`, "Accessible active work dots appear in the header and team pane", 10_000, consoleErrors);
  assert.equal(await page.evaluate(`document.querySelector('.ca-chat-head').innerText.includes("在做") || document.querySelector(${JSON.stringify(TEAM_PANE)}).innerText.includes("在做")`), false);
  await page.evaluate(`document.querySelector('.frame-panel [data-tab="files"] [role="tab"]').click()`);
  await waitUntil(page, `!!document.querySelector('.frame-panel section[aria-label="文件"]') && !document.querySelector(${JSON.stringify(TEAM_PANE)})`, "Files replace team in the same tool column", 10_000, consoleErrors);
  await page.evaluate(`${teamTab}.click()`);
  await waitUntil(page, `${teamTab}?.getAttribute('aria-selected') === 'true'`, "Team tab stays in the shared row", 10_000, consoleErrors);
  await page.evaluate(`document.querySelector('.frame-panel button[aria-label="收起工具列"]').click()`);
  await waitUntil(page, `${tools}?.getAttribute('aria-pressed') === 'false' && !document.querySelector('.frame-panel .tool-column') && history.state?.crossagentsOverlay !== location.hash`, "Shared tool switch closes the whole panel", 10_000, consoleErrors);
  const shortcut = async () => {
    const key = { key: "i", code: "KeyI", windowsVirtualKeyCode: 73, modifiers: 2 };
    await page.send("Input.dispatchKeyEvent", { type: "rawKeyDown", ...key });
    await page.send("Input.dispatchKeyEvent", { type: "keyUp", ...key });
  };
  await shortcut();
  await waitUntil(page, `${tools}?.getAttribute('aria-pressed') === 'true' && ${teamTab}?.getAttribute('aria-selected') === 'true'${narrow ? " && document.querySelector('.frame-panel')?.contains(document.activeElement)" : ""}`, "Ctrl+I opens the same team panel", 10_000, consoleErrors);
  await shortcut();
  await waitUntil(page, `${tools}?.getAttribute('aria-pressed') === 'false' && !document.querySelector('.frame-panel .tool-column') && history.state?.crossagentsOverlay !== location.hash`, "Ctrl+I closes the same panel", 10_000, consoleErrors);
  await page.evaluate(`location.hash = ${JSON.stringify(`#/s/${member.id}/round/${first.id}`)}; location.hash = ${JSON.stringify(`#/s/${solo.id}`)}`);
  await waitUntil(page, `document.querySelector('.ca-chat-title')?.innerText === ${JSON.stringify(solo.topic || "新对话")} && !!document.querySelector('.topbar .ctx-pop-topbar button[aria-haspopup="dialog"]')`, "Solo keeps context usage after rapid navigation", 10_000, consoleErrors);
  await page.evaluate(`${tools}.click()`);
  await waitUntil(page, `!!document.querySelector('.frame-panel .tool-column') && !${teamTab}`, "Solo tool column has no team tab", 10_000, consoleErrors);
  await page.evaluate(`document.querySelector('.frame-panel button[aria-label="收起工具列"]').click()`);
  await page.evaluate(`document.querySelector('.ca-chat-head button[aria-label="更多操作"]').click()`);
  await waitUntil(page, `!!document.querySelector('[role="menu"]')`, "Conversation actions opened", 10_000, consoleErrors);
  const menuText = await page.evaluate(`document.querySelector('[role="menu"]').innerText`);
  assert.equal(await page.evaluate(`document.querySelectorAll('[role="menu"] kbd').length`), 0);
  assert.ok(!menuText.includes("置顶") && !menuText.includes("Esc") && !menuText.includes("Ctrl+") && !menuText.includes("⌘"), "Duplicate menu shortcut and pin labels are absent");
  await page.evaluate(`document.querySelector('.ca-chat-head button[aria-label="更多操作"]').click()`);
  console.log(`[PASS] Real-Hub ${narrow ? "narrow" : "wide"} unified tool column — team routes, tab selection and solo isolation`);
  await verifyTitleEditor(page, fixture, solo, narrow, consoleErrors);
  await verifyTeamPermission(page, fixture.hub, narrow, consoleErrors);
}
