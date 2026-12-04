import assert from "node:assert/strict";
import { createHash, randomUUID } from "node:crypto";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { hubRequest, waitUntil } from "./harness.mjs";

/** Real persisted input and completion events, with deliberately different server timestamps. */
export async function createMessageTimestampFixture(hub, cwd) {
  const created = await hubRequest(hub.port, "POST", "/v1/agents", {
    token: hub.token, body: { name: "Message timestamps", plugin: "claude", cwd },
  });
  assert.equal(created.status, 201, created.text);
  const { id } = created.json();
  const now = Date.now();
  const at = (minutes) => new Date(now - minutes * 60_000).toISOString();
  const events = [];
  const fixture = { id, cases: [] };
  function input(name, minutes, data = {}) {
    const message_id = randomUUID();
    const sent = at(minutes);
    events.push(["agent.input", { message_id, text: name, queued: false, ...data }, sent]);
    const row = { name, message_id, sent, completed: null };
    fixture.cases.push(row);
    return row;
  }
  function start(row, minutes) {
    events.push(["agent.turn_started", { message_id: row.message_id }, at(minutes)]);
  }
  function finish(row, minutes, stop_reason = "end_turn") {
    row.completed = at(minutes);
    events.push(["agent.turn_completed", { message_id: row.message_id, stop_reason }, row.completed]);
  }

  const reply = input("Multiple reply fragments", 210);
  start(reply, 205);
  events.push(
    ["agent.output", { stream: "text", text: "First reply fragment" }, at(200)],
    ["agent.output", { stream: "thought", text: "Reasoning fragment" }, at(190)],
    ["agent.output", { stream: "text", text: "Final reply fragment" }, at(160)],
  );
  finish(reply, 150);

  const bytes = Buffer.from("Timestamp attachment\n");
  const hash = createHash("sha256").update(bytes).digest("hex");
  const dir = join(hub.home, "attachments", id);
  mkdirSync(dir, { recursive: true });
  const path = join(dir, hash + ".txt");
  writeFileSync(path, bytes);
  const attachment = input("Attachment only", 125, {
    text: "", attachments: [{ id: hash, name: "timestamp.txt", mime: "text/plain", size: bytes.length, path }],
  });
  start(attachment, 124);
  finish(attachment, 123);

  const process = input("Process only", 100);
  start(process, 99);
  events.push(["agent.tool_call", {
    tool_call_id: randomUUID(), title: "Read timestamp fixture", kind: "read", status: "completed",
  }, at(98)]);
  finish(process, 97);

  const error = input("Failed processing", 35);
  start(error, 34);
  events.push(["agent.error", { message: "Timestamp fixture failure" }, at(33)]);
  finish(error, 32, "error");

  const answer = input("Answer to question", 30, {
    from: { kind: "answer", question_id: randomUUID(), question: "Timestamp question?", answer: "Yes" },
  });
  start(answer, 29);
  finish(answer, 28);

  const notice = input("Invisible system notice", 25, { from: { kind: "notice" } });
  start(notice, 24);
  finish(notice, 23);
  events.push(["agent.warning", { message: "Timestamp system warning" }, at(22)]);
  const queuedEmpty = input("Empty queued result", 21, { queued: true, queued_reason: "turn_running" });
  start(queuedEmpty, 20.8);
  finish(queuedEmpty, 20.5);

  const withdrawn = input("Withdrawn input", 20, { queued: true });
  events.push(["agent.input_withdrawn", { message_id: withdrawn.message_id }, at(19)]);
  const unknown = randomUUID(), refused = randomUUID();
  events.push(
    ["agent.input_refused", { message_id: unknown, text: "Unknown delivery fixture", reason: "outcome_unknown", from: { kind: "human" } }, at(18)],
    ["agent.input_refused", { message_id: refused, text: "Refused delivery fixture", reason: "steer_write_failed", from: { kind: "notice" } }, at(17)],
  );
  fixture.refused = [unknown, refused];
  const pending = input("Queued input", 15, { queued: true });
  const running = input("Streaming input", 12);
  start(running, 11);
  events.push(["agent.output", { stream: "text", text: "Still streaming" }, at(10)]);

  const db = new DatabaseSync(join(hub.home, "state.db"));
  try {
    db.exec("PRAGMA busy_timeout=5000; BEGIN IMMEDIATE");
    const insert = db.prepare("INSERT INTO events (id, ts, schema, type, data, agent_id, message_id) VALUES (?, ?, 1, ?, ?, ?, ?)");
    for (const [type, data, ts] of events) {
      insert.run(randomUUID(), ts, type, JSON.stringify({ id, ...data }), id,
        type === "agent.input" ? data.message_id : null);
    }
    db.exec("COMMIT");
  } finally {
    db.close();
  }
  const transcript = await hubRequest(hub.port, "GET", `/v1/agents/${id}/transcript`, { token: hub.token });
  assert.equal(transcript.status, 200, transcript.text);
  const snapshot = transcript.json();
  const turns = snapshot.entries.filter(entry => entry.kind === "turn");
  for (const row of fixture.cases) {
    const receipt = snapshot.messages.find(message => message.message_id === row.message_id);
    const turn = turns.find(entry => entry.message_id === row.message_id);
    assert.ok(receipt, row.name);
    assert.equal(Date.parse(receipt.accepted_at), Date.parse(row.sent), row.name);
    if (row.completed) {
      assert.ok(turn, row.name);
      assert.equal(Date.parse(turn.completed_at), Date.parse(row.completed), row.name);
    } else assert.equal(turn?.completed_at ?? null, null, row.name);
    assert.equal(receipt.execution_seq, turn?.seq ?? null, row.name);
    row.sent = receipt.accepted_at;
    row.completed = turn?.completed_at ?? null;
  }
  fixture.expected = [
    { ...reply, stamps: ["sent", "completed"] },
    { ...attachment, stamps: ["sent"] },
    { ...process, stamps: ["sent", "completed"] },
    { ...error, stamps: ["sent", "completed"] },
    { ...answer, stamps: ["sent"] },
    { ...notice, stamps: [] },
    { ...queuedEmpty, stamps: ["sent", "completed"] },
    { ...withdrawn, stamps: ["sent"] },
    { ...pending, stamps: ["sent"] },
    { ...running, stamps: ["sent"] },
  ];
  return fixture;
}

export async function verifyMessageTimestamps(page, fixture, width, errors = []) {
  await page.evaluate(`location.hash = ${JSON.stringify("#/s/" + fixture.id)}`);
  await waitUntil(page, `!!document.querySelector('[data-turn="${fixture.expected.at(-1).message_id}"] .agent-text')`,
    "Real Hub timestamp fixture conversation loaded", 10_000, errors);
  const state = await page.evaluate(`(() => {
    const expected = ${JSON.stringify(fixture.expected)};
    const localTime = iso => {
      const date = new Date(iso);
      const pad = n => String(n).padStart(2, "0");
      return date.getFullYear() + "-" + pad(date.getMonth() + 1) + "-" + pad(date.getDate()) +
        " " + pad(date.getHours()) + ":" + pad(date.getMinutes()) + ":" + pad(date.getSeconds());
    };
    const rows = expected.map(({ message_id }) => {
      const receipt = document.querySelector('[data-receipt="' + message_id + '"]');
      const turn = document.querySelector('[data-turn="' + message_id + '"]');
      if (!receipt && !turn) return null;
      const rows = [receipt, turn].filter(Boolean);
      const times = rows.flatMap(row => [...row.querySelectorAll('time[data-message-time]')].map(time => {
        const bounds = row.getBoundingClientRect();
        const rect = time.getBoundingClientRect();
        const bubble = receipt?.querySelector('.bubble');
        return {
          kind: time.dataset.messageTime, at: time.dateTime, label: time.textContent,
          title: time.title, expectedTitle: localTime(time.dateTime), accessible: time.getAttribute('aria-label'),
          visible: rect.width > 0 && rect.height > 0 && getComputedStyle(time).visibility === "visible",
          fits: rect.left >= bounds.left - 1 && rect.right <= bounds.right + 1 && rect.right <= innerWidth + 1,
          belowBubble: !bubble || rect.top >= bubble.getBoundingClientRect().bottom - 1,
          inCopyRow: !!time.closest('.copy-row'),
        };
      }));
      return {
        times, text: rows.map(row => row.innerText).join(' '),
        bubbles: rows.reduce((count, row) => count + row.querySelectorAll('.bubble').length, 0),
        fragments: turn?.querySelectorAll('.agent-text').length ?? 0,
        finalActions: turn && [...turn.querySelectorAll('.agent-text')].at(-1)?.querySelectorAll('.copy-row button').length || 0,
        replyTimeInFinalFragment: !!turn && !![...turn.querySelectorAll('.agent-text')].at(-1)?.querySelector('time[data-message-time=completed]'),
        attachmentBelow: receipt?.querySelector('[title="timestamp.txt"]')?.getBoundingClientRect().bottom <=
          receipt?.querySelector('time[data-message-time=sent]')?.getBoundingClientRect().top,
        queuedActions: receipt ? [...receipt.querySelectorAll('button')].map(button => button.textContent.trim()) : [],
      };
    });
    return {
      width: innerWidth, rows,
      fits: document.documentElement.scrollWidth <= innerWidth && document.body.scrollWidth <= innerWidth
        && [...document.querySelectorAll(".convo")].every(el => el.scrollWidth <= el.clientWidth + 1),
      refusals: ${JSON.stringify(fixture.refused)}.map(id => {
        const el = document.querySelector('[data-refused="' + id + '"]');
        return el && { text: el.innerText, kinds: [...el.querySelectorAll('time[data-message-time]')].map(time => time.dataset.messageTime) };
      }),
      warning: [...document.querySelectorAll('[data-timeline-notice]')].find(el => el.textContent.includes("Timestamp system warning"))?.querySelectorAll('time[data-message-time]').length,
    };
  })()`);
  const context = `${width}px timestamps: ${JSON.stringify(state)}`;
  assert.equal(state.width, width, context);
  assert.ok(state.fits, context);
  for (const [i, expected] of fixture.expected.entries()) {
    const row = state.rows[i];
    assert.ok(row, expected.name);
    assert.deepEqual(row.times.map(time => time.kind), expected.stamps, expected.name);
    for (const time of row.times) {
      assert.equal(time.at, expected[time.kind], expected.name);
      assert.match(time.label, /^(刚刚|\d+ (分钟|小时)前)$/);
      assert.equal(time.title, time.expectedTitle, expected.name);
      assert.ok(time.accessible?.includes(time.title) && time.visible && time.fits && time.belowBubble, context);
    }
  }
  const [reply, attachment, process, error, answer, , queuedEmpty, withdrawn, pending, running] = state.rows;
  assert.equal(reply.fragments, 2, context);
  assert.deepEqual(reply.times.map(time => time.label), ["3 小时前", "2 小时前"], context);
  assert.ok(reply.replyTimeInFinalFragment && reply.finalActions >= 2 && reply.times[1].inCopyRow, context);
  assert.equal(attachment.bubbles, 0, context);
  assert.ok(attachment.text.includes("timestamp.txt") && attachment.attachmentBelow, context);
  assert.ok(process.text.includes("过程") || process.text.includes("读"), context);
  assert.ok(error.text.includes("本次请求失败"), context);
  assert.ok(answer.text.includes("你的回答：Yes"), context);
  assert.ok(queuedEmpty.text.includes("已处理"), context);
  assert.ok(withdrawn.text.includes("已撤回"), context);
  // This static timestamp fixture is not in the live Inbox. Real pending controls are asserted
  // on the actual admitted queue in queue-lifecycle.mjs.
  assert.ok(!pending.queuedActions.includes("立即发送") && !pending.queuedActions.includes("撤回"), context);
  assert.ok(running.text.includes("Still streaming"), context);
  assert.match(running.times[0].label, /^(12|13) 分钟前$/, context);
  assert.equal(state.warning, 0, context);
  assert.ok(state.refusals[0]?.text.includes("投递结果未知") && !state.refusals[0].text.includes("投递被拒绝"), context);
  assert.ok(state.refusals[1]?.text.includes("投递被拒绝") && state.refusals[1].text.includes("系统通知"), context);
  assert.deepEqual(state.refusals.map(row => row?.kinds), [["reported"], ["reported"]], context);
  console.log(`[PASS] Real-Hub message timestamps — ${width}px, authoritative input/completion, fragments, attachments, queue, notices and streaming`);
}
