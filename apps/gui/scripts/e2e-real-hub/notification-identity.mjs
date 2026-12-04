import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { launchCdpBrowser } from "../cdp-browser.mjs";
import { activeDocumentStream, hubRequest, noSandbox, waitForEventWire, waitUntil } from "./harness.mjs";

// Hub HTTP and SSE are real. Only the native OS notification sink and its tap callback are
// captured in Chrome, which has no native Tauri window. The initial SSE connection is opened
// by the production browser transport before installing this sink.
async function captureNotices(page, documentId) {
  await page.send("Page.addScriptToEvaluateOnNewDocument", {
    source: `(() => {
      const fetch = window.fetch.bind(window);
      const notices = window.__NOTICE_CAPTURE__ = [];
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
              const response = await window.fetch(path, { method, headers: body === null ? {} : { "content-type": "application/json" }, body });
              return { status: response.status, body: await response.text() };
            },
            notify: notice => notices.push(notice),
            onNoticeOpen: listener => {
              open = listener;
              window.__NOTICE_LISTENING__ = true;
              return () => { open = undefined; window.__NOTICE_LISTENING__ = false; };
            },
          };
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
        const seq = Number(insert.run(randomUUID(), ts, type, JSON.stringify(data), id, type === "agent.input" ? message_id : null).lastInsertRowid);
        if (type === "agent.turn_completed") completed.push({ id, seq, ts });
      }
    }
    db.exec("COMMIT");
    return completed;
  } finally {
    db.close();
  }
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
  const staged = await make("Notice Staged");
  const solo = await make("Notice Solo", "/v1/agents");
  const soloTitle = `Solo title ${suffix}`;
  await call("POST", `/v1/agents/${solo.id}/topic`, { topic: soloTitle });
  const run = await call("POST", "/v1/works", { request: "Notice round", planner: lead.id, worker: member.id, team: [member.id], lead_place: "in_place" });
  await call("POST", `/v1/runs/${run.id}/cancel`, {});
  const originalTitle = (await call("GET", `/v1/works/${run.work_id}`)).work.title;
  const roster = (await call("GET", "/v1/agents")).agents;
  const identity = id => roster.find(agent => agent.id === id);
  assert.equal(identity(member.id).team_work_id, run.work_id);
  assert.equal(identity(member.id).now, null);
  assert.equal(identity(staged.id).session_domain, "team");
  assert.equal(identity(staged.id).team_work_id, null);
  assert.equal(identity(solo.id).session_domain, "solo");

  const consoleErrors = [];
  const page = await launchCdpBrowser({ noSandbox, onConsoleError: error => consoleErrors.push(error) });
  const documentId = randomUUID();
  let gate;
  try {
    await captureNotices(page, documentId);
    gate = proxy.holdAgentRoster(documentId);
    await page.navigate(`${proxy.url}/#/work/${run.work_id}`);
    await waitUntil(page, "window.__NOTICE_LISTENING__ === true", "Shared app registered native tap listener", 10_000, consoleErrors);
    const live = await waitForEventWire(proxy, () => activeDocumentStream(proxy, documentId), "Notification browser connected to real Hub SSE");
    await waitForEventWire(proxy, () => gate.responses.some(response => response.status === 200), "Initial real roster is held before browser receives it");
    await waitUntil(page, `document.querySelector('.topbar')?.innerText.includes(${JSON.stringify(originalTitle)})`, "Owning Work is rendered while the roster is still held", 10_000, consoleErrors);
    const teamTitle = `Renamed Work ${suffix}`;
    await call("POST", `/v1/works/${run.work_id}/title`, { title: teamTitle });
    await waitForEventWire(proxy, () => live.events.some(event => event.type === "work.updated"), "Live Work rename establishes the replay cursor");
    await waitUntil(page, `document.querySelector('.topbar')?.innerText.includes(${JSON.stringify(teamTitle)})`, "Browser applied the live Work rename before disconnect", 10_000, consoleErrors);
    const rosterCalls = gate.calls;
    proxy.disconnectEventStream(live);
    const completed = seedTurns(hub, [[member.id, "end_turn"], [solo.id, "end_turn"], [staged.id, "error"], [lead.id, "cancelled"]]);
    const resumed = await waitForEventWire(proxy, () => {
      const stream = activeDocumentStream(proxy, documentId);
      return stream && stream !== live && completed.every(turn => stream.events.some(event => event.seq === turn.seq)) && stream;
    }, "Actual Hub replays all four persisted completion events");
    assert.ok(resumed.lastEventId, "Browser resumes from its own SSE cursor");
    await waitForEventWire(proxy, () => gate.calls > rosterCalls && gate.responses.some(response => response.status === 200 &&
      JSON.parse(response.body).agents.some(agent => agent.id === member.id && Date.parse(agent.last_activity_at) >= Date.parse(completed[0].ts))), "Turn completion reads real roster after the persisted turn");
    assert.deepEqual(await page.evaluate(`window.__NOTICE_CAPTURE__.filter(notice => ${JSON.stringify(completed.map(turn => turn.id))}.includes(notice.agentId))`), [], "No guessed identity while the actual roster response is held");
    gate.release();
    gate = undefined;

    const expected = [
      { title: `${teamTitle} · ${member.name}`, body: "回复完了", agentId: member.id },
      { title: soloTitle, body: "回复完了", agentId: solo.id },
      { title: `团队 · ${staged.name}`, body: "出错了，需要你看一下", agentId: staged.id },
    ];
    await waitUntil(page, `${JSON.stringify(expected.map(notice => notice.agentId))}.every(id => window.__NOTICE_CAPTURE__.some(notice => notice.agentId === id))`, "Resolved team, solo and staged notices emitted", 10_000, consoleErrors);
    const notices = await page.evaluate(`window.__NOTICE_CAPTURE__.filter(notice => ${JSON.stringify(completed.map(turn => turn.id))}.includes(notice.agentId))`);
    assert.deepEqual(notices.sort((a, b) => a.agentId.localeCompare(b.agentId)), expected.sort((a, b) => a.agentId.localeCompare(b.agentId)), "All notices carry the accurate identity, outcome and opaque route target; cancellation is silent and reply text stays private");

    await page.evaluate(`window.__NOTICE_TAP__(${JSON.stringify(member.id)})`);
    await waitUntil(page, `location.hash === ${JSON.stringify(`#/s/${member.id}`)} && document.querySelector('.ca-chat-head')?.innerText.includes(${JSON.stringify(member.name)})`, "Team notice opens that member's actual conversation", 10_000, consoleErrors);
    await page.evaluate(`window.__NOTICE_TAP__(${JSON.stringify(solo.id)})`);
    await waitUntil(page, `location.hash === ${JSON.stringify(`#/s/${solo.id}`)} && document.querySelector('.ca-chat-head')?.innerText.includes(${JSON.stringify(soloTitle)})`, "Solo notice opens the actual titled conversation", 10_000, consoleErrors);
    assert.deepEqual(consoleErrors, []);
    console.log("[PASS] Real-Hub notification identity — cold roster, renamed Work, persisted SSE replay, staged member, cancellation and tap routing");
  } finally {
    gate?.release();
    await page.close();
  }
}
