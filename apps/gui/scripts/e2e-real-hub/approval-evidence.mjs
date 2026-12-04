import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { launchCdpBrowser } from "../cdp-browser.mjs";
import { hubRequest, noSandbox, sleep, startGuiProxyServer, waitUntil } from "./harness.mjs";

function append(hub, id, events) {
  const db = new DatabaseSync(join(hub.home, "state.db"));
  try {
    db.exec("PRAGMA busy_timeout=5000; BEGIN IMMEDIATE");
    const insert = db.prepare("INSERT INTO events (id, ts, schema, type, data, agent_id, message_id) VALUES (?, ?, 1, ?, ?, ?, ?)");
    for (const [type, data] of events) {
      insert.run(randomUUID(), new Date().toISOString(), type, JSON.stringify({ id, ...data }), id, type === "agent.input" ? data.message_id : null);
    }
    db.exec("COMMIT");
  } finally { db.close(); }
}

export async function createApprovalEvidenceFixture(hub, cwd) {
  const created = await hubRequest(hub.port, "POST", "/v1/agents", {
    token: hub.token, body: { name: "Approval evidence fixture", plugin: "claude", cwd },
  });
  assert.equal(created.status, 201, created.text);
  const { id } = created.json();
  const message_id = randomUUID(), session_instance_id = randomUUID();
  const key = { agent_id: id, session_instance_id, message_id: null, request_id: randomUUID() };
  const reused = { ...key, session_instance_id: randomUUID() };
  const call = { agent_id: id, session_instance_id, message_id, vendor_call_id: "linked-action" };
  const link = { call, related: { kind: "approval", key } };
  const resolution = { kind: "allowed", reason: "human", scope: "once" };
  const unknown = { state: "terminal", outcome: { kind: "unknown", evidence: { source: "turn_ended_without_completion" } } };
  append(hub, id, [
    ["agent.input", { message_id, text: "Approval fixture turn", queued: false }],
    ["agent.turn_started", { message_id }],
    ["agent.tool_observed", { key: call, started: true, title: "mcp__crossagents__agent_spawn", kind: null,
      lifecycle: unknown, output_delta: "initial preserved payload", detail_snapshot: { arguments: '{"name":"linked"}', changes: [] } }],
    ["agent.approval_resolved", { key, kind: "execute", title: "Linked approval", resolution, link: null }],
    ["agent.approval_delivered", { key: reused, delivery: { action: "deny", evidence: { kind: "unknown", reason: "write_unconfirmed" } }, link: null }],
    ["agent.approval_resolved", { key: reused, kind: "execute", title: "Independent expired approval", resolution: { kind: "denied", reason: "expired" }, link: null }],
    ["agent.permission", { kind: "execute", title: "Historical permission", decision: "allow" }],
    ["agent.turn_completed", { message_id, stop_reason: "end_turn" }],
    ["agent.permission", { kind: "execute", title: "Idle historical permission", decision: "deny" }],
  ]);
  const read = async () => {
    const response = await hubRequest(hub.port, "GET", `/v1/agents/${id}/transcript`, { token: hub.token });
    assert.equal(response.status, 200, response.text);
    return response.json();
  };
  const snapshot = await read();
  const approvals = snapshot.entries.filter(e => e.kind === "approval");
  assert.equal(approvals.length, 2);
  assert.deepEqual(approvals[0].receipt, { key, resolution, delivery: null });
  assert.equal(approvals[1].receipt.resolution.reason, "expired");
  assert.equal(approvals[1].receipt.delivery.evidence.kind, "unknown");
  assert.equal(snapshot.entries.find(e => e.kind === "turn").items[0].output, "initial preserved payload");
  assert.match(snapshot.entries.at(-1).message, /审批结果未知/);
  return { id, key, link, resolution, unknown, read, firstSeq: approvals[0].seq, secondSeq: approvals[1].seq };
}

export async function verifyApprovalEvidence(page, hub, fixture, errors, replay = false) {
  const { id, key, link, firstSeq, secondSeq } = fixture;
  await page.evaluate(`location.hash = ${JSON.stringify(`#/s/${id}`)}`);
  const ready = (expr, label) => waitUntil(page, expr, label, 15_000, errors);
  const first = `document.querySelector('[data-approval][data-entry="${firstSeq}"]')`;
  const second = `document.querySelector('[data-approval][data-entry="${secondSeq}"]')`;
  await ready(`${first}?.dataset.delivery === 'absent' && ${second}?.dataset.delivery === 'unknown'`, "Independent persisted approval receipts");
  assert.ok(await page.evaluate(`${first}.innerText.includes('人工允许') && ${second}.innerText.includes('审批已到期')`));
  assert.equal(await page.evaluate(`document.querySelectorAll('[data-turn] [data-approval]').length`), 0);
  assert.equal(await page.evaluate(`document.querySelectorAll('.action-line').length`), 1);
  assert.match(await page.evaluate(`document.querySelector('.action-line').innerText`), /结果未知/);
  await page.evaluate(`document.querySelector('.action-line button').click()`);
  await ready(`document.querySelector('.action-line').innerText.includes('initial preserved payload')`, "First observation payload in the actual lazy tool card");
  await page.evaluate(`document.querySelectorAll('.ca-proc-toggle').forEach(button => { if (button.getAttribute('aria-expanded') === 'false') button.click(); })`);
  await ready(`document.querySelector('.ca-proc-list')?.innerText.includes('审批结果未知（历史记录）')`, "Legacy permission is unknown");
  await page.evaluate(`${first}.querySelector('button').click(); ${second}.querySelector('button').click()`);
  assert.equal(await page.evaluate(`Array.from(${first}.querySelectorAll('button')).some(b => b.textContent.includes('关联工具'))`), false);
  assert.equal(await page.evaluate(`Array.from(${second}.querySelectorAll('button')).some(b => b.textContent.includes('关联工具'))`), false);
  const topic = "Approval evidence replay";
  const rename = await hubRequest(hub.port, "POST", `/v1/agents/${id}/topic`, { token: hub.token, body: { topic } });
  assert.equal(rename.status, 200, rename.text);
  await ready(`document.querySelector(".ca-chat-head .ca-chat-title")?.textContent === ${JSON.stringify(topic)}`, "Live SSE cursor before approval delivery");
  append(hub, id, [
    ["agent.approval_delivered", { key, delivery: { action: "allow", evidence: { kind: "written" } }, link }],
    ["agent.approval_delivered", { key, delivery: { action: "allow", evidence: { kind: "queued" } }, link: null }],
    ["agent.approval_resolved", { key, kind: "execute", title: "Conflicting late answer", resolution: { kind: "denied", reason: "human" }, link: null }],
  ]);
  if (replay) {
    await page.evaluate(`window.__keyboardScrollReplay.begin(${JSON.stringify(`/v1/agents/${id}/transcript`)})`);
    try {
      await ready(`${first}?.dataset.delivery === 'written' && ${first}.innerText.includes('查看关联工具')`, "Real SSE replay updates the existing approval and adds the exact link");
      assert.equal(await page.evaluate(`${first}.dataset.resolution`), "allowed");
    } finally {
      await page.evaluate("window.__keyboardScrollReplay.release()");
    }
  }
  const snapshot = await fixture.read();
  const approvals = snapshot.entries.filter(e => e.kind === "approval");
  assert.equal(approvals.length, 2);
  assert.equal(approvals[0].seq, firstSeq);
  assert.deepEqual(approvals[0].link, link);
  assert.deepEqual(approvals[0].receipt, { key, resolution: fixture.resolution, delivery: { action: "allow", evidence: { kind: "written" } } });
  assert.deepEqual(snapshot.entries.find(e => e.kind === "turn").items[0].lifecycle, fixture.unknown);
  // Reload the actual Hub snapshot in Chromium; approval delivery never changes the tool card.
  await page.evaluate("window.__approvalReload = true");
  await page.send("Page.reload");
  await ready(`!window.__approvalReload && ${first}?.dataset.delivery === 'written' && ${second}?.dataset.delivery === 'unknown'`, "Reloaded approval receipts preserve anchors");
  assert.equal(await page.evaluate(`document.querySelectorAll('[data-approval]').length`), 2);
  assert.match(await page.evaluate(`document.querySelector('.action-line').innerText`), /结果未知/);
  console.log("[PASS] Real-Hub approval evidence — independent receipts, legacy unknown, exact late link and unchanged tool evidence");
}

// Real Codex JSON-RPC callback: the browser observes pending requests, authoritative
// settlement and the actual response transport. The marker verifies the vendor outcome.
export async function runApprovalEvidence(binPath, startHub, { width = 1280, web = false } = {}) {
  const mock = resolve(process.env.CROSSAGENTS_MOCK_AGENT || join(dirname(binPath), process.platform === "win32" ? "crossagents-mock-agent.exe" : "crossagents-mock-agent"));
  assert.ok(existsSync(mock), "CI must build crossagents-mock-agent for approval lifecycle E2E");
  const program = JSON.stringify(mock.replaceAll("\\", "/"));
  const hub = await startHub(binPath, { pluginConfig: `
[plugins.codex]
driver = "codex-native"
native_command = [${program}, "app-server"]
models = ["mock-codex"]
` });
  const errors = [];
  const call = async (method, path, body) => {
    const result = await hubRequest(hub.port, method, path, { token: hub.token, body });
    assert.ok(result.status >= 200 && result.status < 300, `${method} ${path}: ${result.status} ${result.text}`);
    return result.text ? result.json() : undefined;
  };
  // The Rust native integration harness seeds an isolated account too. Account
  // detection is disabled here, and managed Codex sessions cannot start without one.
  const account = await call("POST", "/v1/accounts", { id: "approval-fixture", provider: "codex" });
  // This account launches only the local JSON-RPC fixture. Do not depend on a
  // public IP probe to start it in the CLI Hub; tool approval remains guarded.
  await call("POST", `/v1/accounts/${account.id}/egress`, { egress: "allow_direct" });
  async function agent(name, policy) {
    const cwd = join(hub.home, name);
    mkdirSync(cwd);
    // Solo conversation titles are topics, independent of the agent's runtime name.
    const topic = `Approval ${name}`;
    const created = await call("POST", "/v1/agents", { name, topic, cwd, plugin: "codex", model: "mock-codex", config: { account: account.id, permission: "guard", policy } });
    assert.equal(created.topic, topic);
    assert.equal(created.config.account, account.id);
    return created;
  }
  const guarded = await agent("guarded", { human_ask: "timeout", ask_timeout_minutes: 3 });
  const expiring = await agent("expiring", { human_ask: "timeout", ask_timeout_minutes: 0.1 });
  const policy = await agent("policy", { human_ask: "deny" });
  const marker = agent => join(agent.cwd, ".github", "approval-marker");
  let currentRequest;
  const send = async (agent, text = "[tool-marker]") => {
    currentRequest = { agent, text };
    const sent = await call("POST", `/v1/agents/${agent.id}/messages`, { text });
    assert.ok(sent.message_id);
    currentRequest.messageId = sent.message_id;
    return sent;
  };
  const read = agent => call("GET", `/v1/agents/${agent.id}/transcript`);
  async function diagnose({ agent, text, messageId }) {
    // Use the actual transcript, event stream and read-only durable records.
    // The raw tables also distinguish a missing callback from a card hidden by
    // the public endpoint because its live waiter is gone.
    const results = await Promise.allSettled([
      read(agent),
      (async () => {
        const replay = await hubRequest(hub.port, "GET", `/v1/events?since=0&agent=${agent.id}&follow=false`, { token: hub.token });
        return { status: replay.status, text: replay.text };
      })(),
      call("GET", "/v1/questions?all=true"),
      (async () => {
        const db = new DatabaseSync(join(hub.home, "state.db"), { readOnly: true });
        try {
          return {
            approvals: db.prepare("SELECT pending, data FROM approval_records").all()
              .map(row => ({ pending: row.pending, record: JSON.parse(row.data) }))
              .filter(row => row.record.receipt.key.agent_id === agent.id),
            humanItems: db.prepare("SELECT data FROM human_items").all()
              .map(row => JSON.parse(row.data)).filter(item => item.from === agent.id),
          };
        } finally { db.close(); }
      })(),
      (async () => {
        const dir = join(account.home, "mock-threads");
        if (!existsSync(dir)) return [];
        return readdirSync(dir).filter(file => file.endsWith(".json")).map(file => {
          const { id, cwd, model, approvalPolicy, turns } = JSON.parse(readFileSync(join(dir, file), "utf8"));
          return { id, cwd, model, approvalPolicy, turns };
        });
      })(),
    ]);
    console.error("Real approval failure", { agent: agent.id, text, messageId, markerExists: existsSync(marker(agent)) });
    for (const [index, label] of ["transcript", "SSE replay", "questions (including terminal)", "SQLite receipts and cards", "Codex fixture threads"].entries()) {
      const result = results[index];
      console.error(label, result.status === "fulfilled" ? JSON.stringify(result.value) : result.reason);
    }
  }
  async function until(read, predicate, label) {
    const deadline = Date.now() + 12_000;
    let value;
    while (Date.now() < deadline) {
      value = await read();
      if (predicate(value)) return value;
      await sleep(40);
    }
    assert.fail(`${label}: ${JSON.stringify(value)}`);
  }
  const questions = async agent => (await call("GET", "/v1/questions")).items.filter(item => item.from === agent.id && item.action === "approval");
  const waiting = async (agent, messageId) => (await until(async () => {
    const items = await questions(agent);
    if (items.length === 0) {
      const state = await read(agent);
      const turn = state.entries.find(entry => entry.kind === "turn" && entry.message_id === messageId);
      assert.ok(state.agent.status !== "error" && !turn?.completed_at, "approval turn failed or completed without a pending request");
    }
    return items;
  }, items => items.length === 1, "real pending approval"))[0];
  const late = async item => {
    const response = await hubRequest(hub.port, "POST", `/v1/questions/${item.id}/answer`, { token: hub.token, body: { answer: "允许" } });
    assert.equal(response.status, 409, response.text);
  };
  const device = web ? await call("POST", "/v1/devices", { name: "Approval Web E2E", level: "admin", os: "other" }) : undefined;
  const proxy = await startGuiProxyServer(hub.port, web ? undefined : hub.token, { web });
  let page;
  try {
    page = await launchCdpBrowser({ width, height: 844, mobile: width < 720, noSandbox, onConsoleError: msg => errors.push(msg) });
    const ready = (expr, label) => waitUntil(page, expr, label, 15_000, errors);
    const route = agent => `#/s/${agent.id}`;
    const conversationLoaded = agent => ready(`location.hash === ${JSON.stringify(route(agent))} && document.querySelector('.ca-chat-head button.ca-chat-title')?.textContent === ${JSON.stringify(agent.topic)}`, "approval conversation loaded");
    const open = async agent => {
      await page.evaluate(`location.hash = ${JSON.stringify(route(agent))}`);
      await conversationLoaded(agent);
    };
    await page.navigate(`${proxy.url}/${web ? "#/" : route(guarded)}`);
    if (web) {
      const gate = '[data-testid="pairing-gate"]';
      await ready(`!!document.querySelector('${gate}')`, "web pairing available");
      await page.evaluate(`Array.from(document.querySelectorAll('[role="tablist"] button')).find(button => button.textContent.includes('HTTPS')).click()`);
      await page.evaluate(`(() => {
        const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
        for (const [selector, value] of [['input[placeholder="https://hub.example.com"]', ${JSON.stringify(proxy.url)}], ['input[placeholder="cad_..."]', ${JSON.stringify(device.token)}]]) {
          const input = document.querySelector(selector);
          setter.call(input, value);
          input.dispatchEvent(new Event('input', { bubbles: true }));
        }
      })()`);
      await page.evaluate(`Array.from(document.querySelectorAll('${gate} button')).find(button => button.textContent.trim() === '连接 Hub').click()`);
      await ready(`!document.querySelector('${gate}') && !!document.querySelector('.home-composer')`, "web connected to Hub");
      await open(guarded);
    } else await conversationLoaded(guarded);

    const rows = "Array.from(document.querySelectorAll('[data-approval]'))";
    const buttons = "Array.from(document.querySelectorAll('.asks .ask-options button'))";
    const pending = async (agent, messageId) => {
      const item = await waiting(agent, messageId);
      assert.equal(item.status, "open");
      assert.deepEqual(item.options, ["允许", "拒绝"]);
      assert.equal(item.default, "拒绝");
      await ready(`${buttons}.some(b => b.textContent.trim() === "允许") && ${buttons}.some(b => b.textContent.trim() === "拒绝")`, "pending request offers the original permission controls");
      assert.equal(await page.evaluate(`${buttons}.some(b => b.textContent.includes('改答'))`), false);
      return item;
    };
    const verifyReceipt = async (agent, messageId, expected, label, count) => {
      const state = await until(() => read(agent), state => {
        const approvals = state.entries.filter(e => e.kind === "approval");
        return approvals.length === count && approvals.at(-1)?.receipt.delivery?.evidence.kind === "written" && state.entries.some(e => e.kind === "turn" && e.message_id === messageId && e.completed_at);
      }, label);
      const entry = state.entries.filter(e => e.kind === "approval").at(-1);
      assert.deepEqual(entry.receipt.resolution, expected);
      assert.equal(entry.receipt.delivery.action, expected.kind === "allowed" ? "allow" : "deny");
      const turn = state.entries.find(e => e.kind === "turn" && e.message_id === messageId);
      assert.deepEqual(entry.link?.call, turn.items.find(i => i.type === "tool_call").key);
      assert.deepEqual(entry.link?.related, { kind: "approval", key: entry.receipt.key });
      const row = `document.querySelector('[data-approval][data-entry="${entry.seq}"]')`;
      await ready(`${row}?.dataset.delivery === 'written' && ${row}.innerText.includes(${JSON.stringify(label)}) && ${rows}.length === ${count} && ${buttons}.length === 0`, label);
      assert.equal(await page.evaluate(`document.querySelectorAll('[data-turn] [data-approval]').length`), 0);
      return { entry, turn };
    };

    const denied = await send(guarded);
    const deniedItem = await pending(guarded, denied.message_id);
    assert.equal(await page.evaluate(`${rows}.length`), 0);
    assert.ok(!existsSync(marker(guarded)));
    if (width >= 720) {
      const wait = `document.querySelector('[data-wait="${deniedItem.id}"]')`;
      await ready(`!!${wait}`, "same pending permission appears in the conversation list");
      await page.evaluate(`Array.from(${wait}.querySelectorAll('button')).find(b => b.textContent.trim() === "不允许").click()`);
      await ready(`${wait}?.querySelector('[role="status"]')?.textContent.includes('已提交审批答复')`, "wait list acknowledges the submission without inventing delivery");
    } else {
      await page.evaluate(`${buttons}.find(b => b.textContent.trim() === "拒绝").click()`);
    }
    const deniedReceipt = await verifyReceipt(guarded, denied.message_id, { kind: "denied", reason: "human" }, "人工拒绝", 1);
    assert.equal(deniedReceipt.turn.items.find(i => i.type === "tool_call").lifecycle.outcome.kind, "refused");
    assert.ok(!existsSync(marker(guarded)));
    await late(deniedItem);

    const allowed = await send(guarded);
    const allowedItem = await pending(guarded, allowed.message_id);
    assert.equal(await page.evaluate(`${rows}.length`), 1);
    await page.evaluate(`${buttons}.find(b => b.textContent.trim() === "允许").click()`);
    const allowedReceipt = await verifyReceipt(guarded, allowed.message_id, { kind: "allowed", reason: "human", scope: "once" }, "人工允许", 2);
    assert.notDeepEqual(allowedReceipt.entry.receipt.key, deniedReceipt.entry.receipt.key);
    assert.equal(allowedReceipt.turn.items.find(i => i.type === "tool_call").lifecycle.outcome.kind, "succeeded");
    assert.ok(existsSync(marker(guarded)));
    await late(allowedItem);
    rmSync(marker(guarded));

    const cancelledSend = await send(guarded);
    const cancelledItem = await pending(guarded, cancelledSend.message_id);
    await call("POST", `/v1/agents/${guarded.id}/cancel`, {});
    const cancelled = await until(() => read(guarded), state => state.entries.some(entry => entry.kind === "approval" && entry.receipt.resolution?.kind === "cancelled"), "cancelled approval persisted");
    const cancelledEntry = cancelled.entries.find(entry => entry.kind === "approval" && entry.receipt.resolution?.kind === "cancelled");
    assert.deepEqual(cancelledEntry.receipt.resolution, { kind: "cancelled", reason: "human" });
    await ready(`document.querySelector('[data-approval][data-entry="${cancelledEntry.seq}"]')?.innerText.includes('人工取消') && ${buttons}.length === 0`, "cancelled approval is terminal");
    await late(cancelledItem);
    assert.ok(!existsSync(marker(guarded)));

    await open(expiring);
    const expiry = await send(expiring);
    const expiryItem = await pending(expiring, expiry.message_id);
    await verifyReceipt(expiring, expiry.message_id, { kind: "denied", reason: "expired" }, "审批已到期", 1);
    await late(expiryItem);
    assert.ok(!existsSync(marker(expiring)));
    assert.equal(await page.evaluate(`Array.from(document.querySelectorAll('.asks button')).some(b => b.textContent.includes("改答"))`), false);

    await open(policy);
    const refused = await send(policy);
    await verifyReceipt(policy, refused.message_id, { kind: "denied", reason: "policy" }, "策略拒绝", 1);
    assert.ok(!existsSync(marker(policy)));
    const permitted = await send(policy, "[tool git status]");
    await verifyReceipt(policy, permitted.message_id, { kind: "allowed", reason: "policy", scope: "once" }, "策略允许", 2);
    assert.equal(await page.evaluate(`document.documentElement.scrollWidth <= innerWidth && document.body.scrollWidth <= innerWidth`), true);
    assert.deepEqual(errors, [], errors.join("\n"));
    console.log(`[PASS] Real approval callback + Chromium ${web ? "web" : width}: pending, human decision, policy, expiry, delivery, cancellation, actual marker and late-answer denial`);
  } catch (error) {
    if (currentRequest) await diagnose(currentRequest);
    throw error;
  } finally {
    await page?.close();
    await proxy.close();
  }
}
