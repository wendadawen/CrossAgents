import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { launchCdpBrowser } from "../cdp-browser.mjs";
import { activeDocumentStream, hubRequest, noSandbox, waitForEventWire, waitUntil } from "./harness.mjs";

// Hub HTTP and SSE are real. The native OS sink and tap callback are captured in Chrome.
// Hold roster delivery to the app after draining the real HTTP body: holding responses at the
// HTTP/1.1 proxy would tie up Chrome's per-origin connections during completion replay.
async function captureNotices(page, documentId) {
  await page.send("Page.addScriptToEvaluateOnNewDocument", {
    source: `(() => {
      const fetch = window.fetch.bind(window);
      const notices = window.__NOTICE_CAPTURE__ = [];
      window.__NOTICE_PENDING_IDENTITY__ = 0;
      const reads = window.__NOTICE_READS__ = [];
      const rosterReleased = new Promise(resolve => { window.__NOTICE_RELEASE_ROSTER__ = resolve; });
      let open;
      let installed = false;
      window.__NOTICE_TAP__ = id => open(id);
      window.fetch = (input, init) => {
        const url = new URL(input instanceof Request ? input.url : input, location.href);
        if (url.origin !== location.origin) return fetch(input, init);
        const headers = new Headers(init?.headers ?? (input instanceof Request ? input.headers : undefined));
        headers.set("x-real-hub-document-id", ${JSON.stringify(documentId)});
        const pending = fetch(input, { ...init, headers });
        if (url.pathname === "/v1/events" && !installed) {
          installed = true;
          window.crossagents = {
            request: async (method, path, body) => {
              const identity = method === "GET" && ["/v1/agents", "/v1/works"].includes(path);
              if (identity) window.__NOTICE_PENDING_IDENTITY__++;
              try {
                const response = await window.fetch(path, { method, headers: body === null ? {} : { "content-type": "application/json" }, body });
                return { status: response.status, body: await response.text() };
              } finally {
                if (identity) window.__NOTICE_PENDING_IDENTITY__--;
              }
            },
            notify: notice => notices.push(notice),
            onNoticeOpen: listener => {
              open = listener;
              window.__NOTICE_LISTENING__ = true;
              return () => { open = undefined; window.__NOTICE_LISTENING__ = false; };
            },
          };
        }
        if ((init?.method ?? (input instanceof Request ? input.method : "GET")) === "GET" && ["/v1/agents", "/v1/works"].includes(url.pathname)) {
          const read = { path: url.pathname };
          reads.push(read);
          return pending.then(async response => {
            read.status = response.status;
            if (response.status === 200) {
              const body = await response.clone().json();
              if (read.path === "/v1/agents") {
                read.agents = body.agents.map(({ id, session_domain, team_work_id, last_activity_at, now }) => ({ id, session_domain, team_work_id, last_activity_at, now }));
              } else {
                read.works = body.works.map(({ id, title, lead }) => ({ id, title, lead }));
              }
            }
            if (read.path === "/v1/agents") await rosterReleased;
            return response;
          });
        }
        return pending;
      };
    })();`,
  });
}

// Persist complete turns through the same SQLite event schema that the Hub replays. No fake
// roster, fake browser event dispatch, or task state inference enters the notification path.
function seedTurns(hub, turns) {
  const db = new DatabaseSync(join(hub.home, "state.db"));
  const completed = [];
  try {
    db.exec("PRAGMA busy_timeout=5000; BEGIN IMMEDIATE");
    const insert = db.prepare("INSERT INTO events (id, ts, schema, type, data, agent_id, message_id) VALUES (?, ?, 1, ?, ?, ?, ?)");
    for (const [id, stop_reason] of turns) {
      const message_id = randomUUID();
      const ts = new Date().toISOString();
      for (const [type, data] of [
        ["agent.input", { id, message_id, text: "private-notice-fixture", queued: false }],
        ["agent.turn_started", { id, message_id }],
        ["agent.output", { id, stream: "text", text: "private-reply-fixture" }],
        ["agent.turn_completed", { id, message_id, stop_reason }],
      ]) {
        const seq = Number(insert.run(randomUUID(), ts.replace("Z", "+00:00"), type, JSON.stringify(data), id, type === "agent.input" ? message_id : null).lastInsertRowid);
        if (type === "agent.turn_completed") completed.push({ id, seq, ts, message_id, stop_reason });
      }
    }
    db.exec("COMMIT");
    return completed;
  } finally {
    db.close();
  }
}

// Use the actual persisted run and task schema for active claims. The Hub projects the
// worker/reviewer role from these rows over its real /v1/agents route; no CLI vendor is needed.
function seedActiveClaims(hub, previousRun, member, reviewer) {
  const now = new Date().toISOString();
  const run = { ...previousRun, id: randomUUID(), status: "running", note: null, created_at: now, updated_at: now };
  const db = new DatabaseSync(join(hub.home, "state.db"));
  try {
    db.exec("PRAGMA busy_timeout=5000; BEGIN IMMEDIATE");
    db.prepare("INSERT INTO runs (id, status, created_at, updated_at, data) VALUES (?, ?, ?, ?, ?)")
      .run(run.id, run.status, now, now, JSON.stringify(run));
    const taskInsert = db.prepare("INSERT INTO tasks (id, run_id, status, created_at, updated_at, data) VALUES (?, ?, ?, ?, ?, ?)");
    const claimInsert = db.prepare("INSERT INTO agent_claims (agent_id, run_id, task_id, role, fresh, since) VALUES (?, ?, ?, ?, 0, ?)");
    claimInsert.run(run.planner, run.id, null, "lead", now);
    for (const [agent, role, status] of [[member, "worker", "running"], [reviewer, "reviewer", "reviewing"]]) {
      const task = {
        id: randomUUID(), run_id: run.id, key: `private-${role}`, title: `Private ${role} task`, spec: { goal: "Notification test" },
        issuer: run.planner, assignee: role === "worker" ? agent.id : null, reviewer: role === "reviewer" ? agent.id : null,
        status, attempts: 1, created_at: now, updated_at: now,
      };
      taskInsert.run(task.id, run.id, status, now, now, JSON.stringify(task));
      claimInsert.run(agent.id, run.id, task.id, role, now);
    }
    db.exec("COMMIT");
  } finally {
    db.close();
  }
  return run.id;
}

/** Run against the actual built GUI, Hub process, persisted roster, Work and SSE replay. */
export async function verifyNotificationIdentity(hub, proxy) {
  const call = async (method, path, body) => {
    const response = await hubRequest(hub.port, method, path, { token: hub.token, body });
    assert.ok(response.status >= 200 && response.status < 300, `${method} ${path}: ${response.status} ${response.text}`);
    return response.json();
  };
  const suffix = randomUUID().slice(0, 8);
  const cwd = join(hub.home, `notice-identity-${suffix}`);
  mkdirSync(cwd);
  const make = (name, path = "/v1/team-agents") => call("POST", path, { name: `${name} ${suffix}`, plugin: "claude", cwd });
  const lead = await make("Notice Lead");
  const member = await make("Notice Member");
  const reviewer = await make("Notice Reviewer");
  const departed = await make("Notice Departed");
  const staged = await make("Notice Staged");
  const solo = await make("Notice Solo", "/v1/agents");
  const soloTitle = `Solo title ${suffix}`;
  await call("POST", `/v1/agents/${solo.id}/topic`, { topic: soloTitle });
  const run = await call("POST", "/v1/works", { request: "Notice round", planner: lead.id, worker: member.id, team: [member.id, reviewer.id, departed.id], lead_place: "in_place" });
  await call("POST", `/v1/runs/${run.id}/cancel`, {});
  await call("PUT", `/v1/works/${run.work_id}/team`, { members: [member.id, reviewer.id], worker: member.id });
  const owningWork = (await call("GET", `/v1/works/${run.work_id}`)).work;
  const originalTitle = owningWork.title;
  assert.equal(owningWork.lead, lead.id);
  assert.ok(!owningWork.team.includes(departed.id));
  const previousRun = (await call("GET", `/v1/runs/${run.id}`)).run;
  const activeRunId = seedActiveClaims(hub, previousRun, member, reviewer);
  const roster = (await call("GET", "/v1/agents")).agents;
  const identity = id => roster.find(agent => agent.id === id);
  assert.equal(identity(lead.id).team_work_id, run.work_id);
  assert.equal(identity(lead.id).now?.kind, "lead");
  assert.equal(identity(member.id).team_work_id, run.work_id);
  assert.equal(identity(member.id).now?.kind, "working");
  assert.equal(identity(member.id).now?.run_id, activeRunId);
  assert.equal(identity(reviewer.id).team_work_id, run.work_id);
  assert.equal(identity(reviewer.id).now?.kind, "reviewing");
  assert.equal(identity(reviewer.id).now?.run_id, activeRunId);
  assert.equal(identity(departed.id).team_work_id, run.work_id);
  assert.equal(identity(departed.id).now, null);
  assert.equal(identity(staged.id).session_domain, "team");
  assert.equal(identity(staged.id).team_work_id, null);
  assert.equal(identity(solo.id).session_domain, "solo");

  const consoleErrors = [];
  const page = await launchCdpBrowser({ noSandbox, onConsoleError: error => consoleErrors.push(error) });
  const documentId = randomUUID();
  try {
    await captureNotices(page, documentId);
    await page.navigate(`${proxy.url}/#/work/${run.work_id}`);
    await waitUntil(page, "window.__NOTICE_LISTENING__ === true", "Shared app registered native tap listener", 10_000, consoleErrors);
    const live = await waitForEventWire(proxy, () => activeDocumentStream(proxy, documentId), "Notification browser connected to real Hub SSE");
    await waitUntil(page, 'window.__NOTICE_READS__.some(read => read.path === "/v1/agents" && read.status === 200 && read.agents)', "Initial real roster is held before the shared app receives it", 10_000, consoleErrors);
    await waitUntil(page, `document.querySelector('.topbar')?.innerText.includes(${JSON.stringify(originalTitle)})`, "Owning Work is rendered while the roster is still held", 10_000, consoleErrors);
    const teamTitle = `Renamed Work ${suffix}`;
    await call("POST", `/v1/works/${run.work_id}/title`, { title: teamTitle });
    await waitForEventWire(proxy, () => live.events.some(event => event.type === "work.updated"), "Live Work rename establishes the replay cursor");
    await waitUntil(page, `document.querySelector('.topbar')?.innerText.includes(${JSON.stringify(teamTitle)})`, "Browser applied the live Work rename before disconnect", 10_000, consoleErrors);
    const readsBeforeTurns = await page.evaluate("window.__NOTICE_READS__.length");
    proxy.disconnectEventStream(live);
    const completed = seedTurns(hub, [[member.id, "end_turn"], [reviewer.id, "end_turn"], [departed.id, "end_turn"], [solo.id, "end_turn"], [staged.id, "error"], [lead.id, "cancelled"], [lead.id, "end_turn"]]);
    const roles = [[lead.id, "lead"], [member.id, "working"], [reviewer.id, "reviewing"]];
    const persisted = (await call("GET", "/v1/agents")).agents;
    for (const [id, kind] of roles) {
      const agent = persisted.find(agent => agent.id === id);
      assert.equal(agent?.now?.kind, kind, `Persisted ${kind} claim after turns`);
      assert.equal(agent?.now?.run_id, activeRunId);
      assert.equal(agent?.team_work_id, run.work_id);
      assert.ok(Date.parse(agent.last_activity_at) >= Date.parse(completed.findLast(turn => turn.id === id).ts), `Persisted ${kind} activity after its turn: ${agent.last_activity_at}`);
    }
    const resumed = await waitForEventWire(proxy, () => {
      const stream = activeDocumentStream(proxy, documentId);
      return stream && stream !== live && completed.every(turn => stream.events.some(event => event.seq === turn.seq)) && stream;
    }, "Actual Hub replays all persisted completion events");
    assert.ok(resumed.lastEventId, "Browser resumes from its own SSE cursor");
    assert.deepEqual(resumed.events.filter(event => completed.some(turn => turn.seq === event.seq)).map(event => [event.seq, event.type, event.agent, event.message, Date.parse(event.ts)]), completed.map(turn => [turn.seq, "agent.turn_completed", turn.id, turn.message_id, Date.parse(turn.ts)]), "Replay carries each persisted completion's actual identity and timestamp");
    const expectedIdentities = roles.map(([id, kind]) => ({ id, kind, ts: completed.findLast(turn => turn.id === id).ts }));
    await waitUntil(page, `window.__NOTICE_READS__.slice(${readsBeforeTurns}).some(read =>
      read.path === "/v1/agents" && read.status === 200 && read.agents &&
      ${JSON.stringify(expectedIdentities)}.every(expected => read.agents.some(agent =>
        agent.id === expected.id && agent.session_domain === "team" &&
        agent.team_work_id === ${JSON.stringify(run.work_id)} && agent.now?.kind === expected.kind &&
        agent.now?.run_id === ${JSON.stringify(activeRunId)} && Date.parse(agent.last_activity_at) >= Date.parse(expected.ts))))`, "Turn completion reads actual Leader, worker and reviewer identities after the persisted turns", 10_000, consoleErrors);
    assert.deepEqual(await page.evaluate(`window.__NOTICE_CAPTURE__.filter(notice => ${JSON.stringify(completed.map(turn => turn.id))}.includes(notice.agentId))`), [], "No guessed identity while the actual roster response is held");
    const readsBeforeRelease = await page.evaluate("window.__NOTICE_READS__.length");
    await page.evaluate("window.__NOTICE_RELEASE_ROSTER__()");

    const expected = [{ title: `${teamTitle} · ${lead.name}`, body: "回复完了", agentId: lead.id }];
    await waitUntil(page, `window.__NOTICE_CAPTURE__.some(notice => notice.agentId === ${JSON.stringify(lead.id)})`, "Resolved Leader notice emitted", 10_000, consoleErrors);
    await waitUntil(page, `window.__NOTICE_PENDING_IDENTITY__ === 0`, "All identity lookups have settled before asserting negative cases", 10_000, consoleErrors);
    assert.ok(await page.evaluate(`window.__NOTICE_READS__.slice(${readsBeforeRelease}).some(read =>
      read.path === "/v1/works" && read.status === 200 && read.works?.some(work =>
        work.id === ${JSON.stringify(run.work_id)} && work.lead === ${JSON.stringify(lead.id)} && work.title === ${JSON.stringify(teamTitle)}))`), "Notice resolution read actual renamed Work leadership after the persisted turns and roster release");
    await page.evaluate(`new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)))`);
    const notices = await page.evaluate(`window.__NOTICE_CAPTURE__.filter(notice => ${JSON.stringify(completed.map(turn => turn.id))}.includes(notice.agentId))`);
    assert.deepEqual(notices, expected, "Only the owning Work Leader's non-cancelled turn produces a notice; worker, reviewer, departed, solo and staging turns are silent");

    await page.evaluate(`location.hash = ${JSON.stringify(`#/s/${solo.id}`)}`);
    await waitUntil(page, `location.hash === ${JSON.stringify(`#/s/${solo.id}`)} && document.querySelector('.ca-chat-head')?.innerText.includes(${JSON.stringify(soloTitle)})`, "Navigate away from the Work to a real solo conversation", 10_000, consoleErrors);
    await page.evaluate(`window.__NOTICE_TAP__(${JSON.stringify(lead.id)})`);
    await waitUntil(page, `location.hash === ${JSON.stringify(`#/work/${run.work_id}`)} && document.querySelector('.ca-chat-head')?.innerText.includes(${JSON.stringify(teamTitle)})`, "Leader notice opens the actual owning Work conversation", 10_000, consoleErrors);
    assert.deepEqual(consoleErrors, []);
    console.log("[PASS] Real-Hub notification identity — only owning Work Leader, cold roster, live work rename, persisted worker/reviewer/solo/Leader turns and tap routing");
  } catch (error) {
    console.error("[Notification identity HTTP evidence]", await page.evaluate("JSON.stringify(window.__NOTICE_READS__)").catch(() => "unavailable"));
    throw error;
  } finally {
    await page.evaluate("window.__NOTICE_RELEASE_ROSTER__?.()").catch(() => {});
    await page.close();
  }
}
