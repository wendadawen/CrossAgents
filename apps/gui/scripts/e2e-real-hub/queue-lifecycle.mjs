import assert from "node:assert/strict";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { launchCdpBrowser } from "../cdp-browser.mjs";
import { activeDocumentStream, eventDocument, hubRequest, noSandbox, sleep, startGuiProxyServer, startRealHub, trackEventDocuments, waitForEventWire, waitUntil } from "./harness.mjs";

/** End-to-end queue admission and consumption with real Hub storage, drivers and SSE. */
export async function runQueueLifecycle(binPath, { width = 1280, web = false, startHub = startRealHub } = {}) {
  const mock = resolve(process.env.CROSSAGENTS_MOCK_AGENT || join(dirname(binPath), process.platform === "win32" ? "crossagents-mock-agent.exe" : "crossagents-mock-agent"));
  assert.ok(existsSync(mock), "CI must build crossagents-mock-agent for queue lifecycle E2E");
  const program = JSON.stringify(mock.replaceAll("\\", "/"));
  const hub = await startHub(binPath, { pluginConfig: `
[plugins.queue-owner]
driver = "claude-native"
native_command = [${program}, "stream-json", "--steer-merge"]
models = ["fixture"]
[plugins.queue-peer]
command = [${program}]
models = ["fixture"]
` });
  let proxy;
  let page;
  const errors = [];
  try {
    async function call(method, path, body, token = hub.token) {
      const response = await hubRequest(hub.port, method, path, { token, body });
      assert.ok(response.status >= 200 && response.status < 300, `${method} ${path}: ${response.status} ${response.text}`);
      return response.text ? response.json() : undefined;
    }
    const owner = await call("POST", "/v1/team-agents", { name: "Queue Owner", cwd: hub.home, plugin: "queue-owner", model: "fixture" });
    const peer = await call("POST", "/v1/team-agents", { name: "Queue Peer", cwd: hub.home, plugin: "queue-peer", model: "fixture" });
    const run = await call("POST", "/v1/works", { request: "Queue fixture work", planner: owner.id, worker: peer.id, team: [peer.id], lead_place: "in_place" });
    await call("POST", `/v1/runs/${run.id}/cancel`, {});
    const path = `/v1/agents/${owner.id}`;
    const snapshot = () => call("GET", `${path}/transcript`);
    const send = (text, steer = false) => call("POST", `${path}/messages`, { text, steer });
    const turnOf = (t, id) => t.entries.find(e => e.kind === "turn" && e.message_id === id);
    async function untilSnapshot(predicate, label) {
      const deadline = Date.now() + 12_000;
      let last;
      while (Date.now() < deadline) {
        last = await snapshot();
        if (predicate(last)) return last;
        await sleep(40);
      }
      assert.fail(`${label}; delivery=${JSON.stringify(last?.delivery)} pending=${JSON.stringify(last?.pending)}`);
    }
    async function agentToken(id) {
      const deadline = Date.now() + 10_000;
      const file = join(hub.home, "agent-tokens.json");
      while (Date.now() < deadline) {
        try {
          const token = Object.entries(JSON.parse(readFileSync(file, "utf8"))).find(([, identity]) => identity.agent === id)?.[0];
          if (token) return token;
        } catch { /* the Hub is updating the token file */ }
        await sleep(40);
      }
      assert.fail(`No real agent token for ${id}`);
    }
    await untilSnapshot(t => t.delivery.state === "idle", "fixture work cancelled");
    // Make an old persisted page through real input/start/output/completion, with no SQLite seeding.
    const history = [];
    for (let n = 0; n < 27; n++) {
      const sent = await send(`Queue history ${n} ${"history paragraph ".repeat(6)}`);
      history.push(sent.message_id);
      await untilSnapshot(t => !!turnOf(t, sent.message_id)?.completed_at && t.delivery.state === "idle", `history ${n} completes`);
    }
    const peerStart = await call("POST", `/v1/agents/${peer.id}/messages`, { text: "Start real peer transport" });
    assert.ok(peerStart.message_id);
    const [ownerToken, peerToken] = await Promise.all([agentToken(owner.id), agentToken(peer.id)]);
    const running = (await send("Queue long turn [wait-steer]")).message_id;
    await untilSnapshot(t => turnOf(t, running)?.items.some(item => item.type === "output" && item.text.includes("waiting")), "long turn waits for steer");

    const device = web ? await call("POST", "/v1/devices", { name: "Queue Web E2E", level: "admin", os: "other" }) : undefined;
    proxy = await startGuiProxyServer(hub.port, web ? undefined : hub.token, { web });
    page = await launchCdpBrowser({ width, height: 844, mobile: width < 720, noSandbox, onConsoleError: msg => errors.push(msg) });
    await trackEventDocuments(page);
    const ready = (expr, label) => waitUntil(page, expr, label, 12_000, errors);
    const route = `#/s/${owner.id}`;
    await page.navigate(`${proxy.url}/${web ? "#/" : route}`);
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
      await page.evaluate(`location.hash = ${JSON.stringify(route)}`);
    }
    const execution = id => `document.querySelector('[data-turn="${id}"]')`;
    const receipt = id => `document.querySelector('[data-receipt="${id}"]')`;
    const count = n => n ? `document.querySelector('[data-queue-count]')?.dataset.queueCount === '${n}'` : `!document.querySelector('[data-queue-count]')`;
    await ready(`!!${execution(running)}?.querySelector('.working')`, "running execution in Chromium");
    const documentId = await eventDocument(page);
    const stream = () => activeDocumentStream(proxy, documentId);
    await waitForEventWire(proxy, stream, "live real SSE stream");

    const human = [];
    for (let n = 0; n < 10; n++) {
      const sent = await send(`Queued human ${n} [wait-steer]`);
      assert.equal(sent.queued, true);
      human.push(sent.message_id);
    }
    const peerSent = await call("POST", "/v1/me/tools/agent_send", { to: owner.id, text: "Queued peer work [wait-steer]" }, peerToken);
    const peerId = peerSent.messages[0].message_id;
    await call("POST", "/v1/me/tools/remind_set", { after_minutes: 0.02, note: "Queued system notice [wait-steer]" }, ownerToken);
    const queued = await untilSnapshot(t => t.pending.length === 12, "12 waiting inputs");
    const noticeId = queued.messages.find(m => queued.pending.includes(m.message_id) && m.from?.kind === "notice")?.message_id;
    assert.ok(noticeId);
    const ids = [...human, peerId, noticeId];
    assert.deepEqual(queued.pending, ids);
    assert.equal(queued.delivery.queued, ids.length);
    assert.deepEqual(queued.messages.find(m => m.message_id === peerId).from, { kind: "agent", agent_id: peer.id });
    await ready(count(12), "12 pending in shared GUI");
    await page.evaluate(`(() => { const button = document.querySelector('[data-queue-count] button'); if (button.getAttribute('aria-expanded') !== 'true') button.click(); })()`);
    await ready(`JSON.stringify([...document.querySelectorAll('[data-queued-message]')].map(e => e.dataset.queuedMessage)) === ${JSON.stringify(JSON.stringify(ids))}`, "queue order equals authoritative pending IDs");
    assert.equal(await page.evaluate(`document.querySelector('[data-queued-message="${peerId}"]').innerText.includes('Queue Peer')`), true);
    assert.equal(await page.evaluate(`document.querySelector('[data-queued-message="${noticeId}"]').innerText.includes('系统通知')`), true);
    for (const id of human) {
      assert.equal(await page.evaluate(`document.querySelectorAll('[data-receipt="${id}"]').length`), 1);
      assert.equal(await page.evaluate(`!!${execution(id)}`), false);
    }
    assert.ok(await page.evaluate(`(() => { const buttons = [...${receipt(human[0])}.querySelectorAll('button')].map(b => b.textContent.trim()); return buttons.includes('立即发送') && buttons.includes('撤回'); })()`), "real pending human has original queue controls");
    // Make room for the reading surface on the narrow form factor.
    await page.evaluate(`document.querySelector('[data-queue-count] button').click()`);

    const tiny = await call("GET", `${path}/transcript?limit=1&slim=true`);
    assert.deepEqual(tiny.pending, ids);
    assert.equal(tiny.active_turn.message_id, running);
    // An old message starts a history fetch by message identity, landing on its execution seq.
    await page.evaluate(`location.hash = ${JSON.stringify(`${route}/m/${history[0]}`)}`);
    await ready(`!!${execution(history[0])} && !document.querySelector('.convo').hasAttribute('data-following') && Math.abs(${execution(history[0])}.getBoundingClientRect().top - document.querySelector('.convo').getBoundingClientRect().top) < 48`, "real old page opens at deep link");
    const oldOffset = await page.evaluate(`${execution(history[0])}.getBoundingClientRect().top - document.querySelector('.convo').getBoundingClientRect().top`);
    const live = await waitForEventWire(proxy, stream, "existing stream before disconnect");
    const cursor = live.events.at(-1).seq;
    proxy.disconnectEventStream(live);
    const release = await send("Release long queue turn", true);
    assert.equal(release.steered, true);
    const firstActive = await untilSnapshot(t => turnOf(t, running)?.completed_at && turnOf(t, human[0])?.items.some(item => item.type === "output" && item.text.includes("waiting")), "first pending execution starts after release");
    const firstSeq = turnOf(firstActive, human[0]).seq;
    const resumed = await waitForEventWire(proxy, () => {
      const next = stream();
      return next && next !== live && next.events.some(event => event.seq === firstSeq) && next;
    }, "reconnection replays real execution start");
    const since = Number(new URL(resumed.url, proxy.url).searchParams.get("since"));
    assert.ok(since <= cursor && since < firstSeq);
    await ready(count(11), "replayed queue shrinks to 11");
    assert.equal(await page.evaluate(`document.querySelector('.convo').hasAttribute('data-following')`), false);
    assert.ok(Math.abs(await page.evaluate(`${execution(history[0])}.getBoundingClientRect().top - document.querySelector('.convo').getBoundingClientRect().top`) - oldOffset) <= 2, "history anchor survives processing during reconnect");
    const box = await page.evaluate(`(() => { const r = document.querySelector('.convo').getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + r.height / 2 }; })()`);
    await page.send("Input.dispatchMouseEvent", { type: "mouseWheel", ...box, deltaX: 0, deltaY: 99999 });
    await ready(`document.querySelector('.convo').hasAttribute('data-following') && !!${execution(human[0])}?.querySelector('.working')`, "real scroll back to live queue execution");
    // The first long turn's actual receipt/read times belong to the accepted insertion.
    const steer = turnOf(firstActive, running).items.find(item => item.type === "steer" && item.message_id === release.message_id);
    assert.ok(steer?.accepted_at && steer.read_at);
    await ready(`(() => { const e = document.querySelector('[data-steer="${release.message_id}"]'); return e?.querySelector('time[data-message-time=received]')?.dateTime === ${JSON.stringify(steer.accepted_at)} && e?.querySelector('time[data-message-time=read]')?.dateTime === ${JSON.stringify(steer.read_at)} && !e.querySelector('time[data-message-time=completed]'); })()`, "steer timestamps are server-authored");

    for (const [index, id] of ids.entries()) {
      const active = await untilSnapshot(t => turnOf(t, id)?.items.some(item => item.type === "output" && item.text.includes("waiting")) && !turnOf(t, id).completed_at && t.delivery.queued === ids.length - index - 1, `execution ${index + 1} running`);
      const turn = turnOf(active, id);
      assert.deepEqual(active.pending, ids.slice(index + 1));
      assert.equal(active.delivery.state, "turn");
      await ready(`${count(ids.length - index - 1)} && !!${execution(id)}?.querySelector('.working') && ${execution(id)}.dataset.entry === '${turn.seq}'`, `execution ${index + 1} visible at its new seq`);
      assert.equal(await page.evaluate(`document.querySelectorAll('[data-turn="${id}"]').length`), 1);
      assert.ok(await page.evaluate(`(() => { const e = ${execution(id)}; const r = e.getBoundingClientRect(); const c = document.querySelector('.convo').getBoundingClientRect(); return r.top < c.bottom && r.bottom > c.top; })()`), "active execution is visible without searching history");
      if (id === peerId || id === noticeId) {
        assert.ok(await page.evaluate(`${execution(id)}.innerText.includes(${JSON.stringify(id === peerId ? "Queue Peer" : "系统通知")})`));
      } else {
        const original = active.messages.find(m => m.message_id === id);
        assert.equal(await page.evaluate(`${receipt(id)}?.dataset.entry`), String(original.accepted_seq));
        assert.equal(await page.evaluate(`${execution(id)}.querySelectorAll('.bubble').length`), 0);
      }
      if (index === 4) {
        // An ordinary queued turn can end by cancellation. The final notice must finish normally
        // so the Hub can settle its notice version, instead of scheduling a retry.
        await call("POST", `${path}/cancel`, {});
      } else {
        const sent = await send(`Release queued ${index + 1}`, true);
        assert.equal(sent.steered, true);
      }
      const ended = await untilSnapshot(t => !!turnOf(t, id)?.completed_at, `execution ${index + 1} completed`);
      const completed = turnOf(ended, id);
      await ready(`${execution(id)}?.querySelector('time[data-message-time=completed]')?.dateTime === ${JSON.stringify(completed.completed_at)} && !${execution(id)}?.querySelector('.working')`, `execution ${index + 1} completion time`);
      assert.equal(completed.stop_reason, index === 4 ? "cancelled" : "end_turn");
    }
    const finished = await untilSnapshot(t => t.delivery.state === "idle" && !t.pending.length, "last execution has ended");
    assert.equal(finished.active_turn, null);
    await ready(`!document.querySelector('[data-queue-count]') && !${execution(ids.at(-1))}?.querySelector('.working') && ${execution(ids[4])}.innerText.includes('本次请求已中断')`, "true cancelled state and final idle queue");
    // The old receipt points to the newer execution, even after reloading the earlier page.
    await page.evaluate(`location.hash = ${JSON.stringify(`${route}/m/${history[1]}`)}`);
    await ready(`!!${receipt(human[0])}`, "old queued receipt is retained");
    await page.evaluate(`Array.from(${receipt(human[0])}.querySelectorAll('button')).find(b => b.textContent.includes('查看处理结果')).click()`);
    await ready(`!!${execution(human[0])} && Math.abs(${execution(human[0])}.getBoundingClientRect().top - document.querySelector('.convo').getBoundingClientRect().top) < 48`, "old receipt link navigates to execution seq");
    // A hash-only navigation would not reload the document or fire Page.loadEventFired.
    await page.navigate(`${proxy.url}/?reload=1${route}`);
    assert.notEqual(await eventDocument(page), documentId, "fresh browser document after reload");
    await ready(`!!${execution(ids.at(-1))} && !document.querySelector('[data-queue-count]')`, "fresh snapshot after reload");
    // An actual stream rule is a system insertion, not a human bubble. Its receipt and read
    // times belong to the persisted steer, even when the read event arrives before acceptance.
    const ruleCwd = join(hub.home, "system-steer");
    const rules = join(ruleCwd, ".crossagents", "rules");
    mkdirSync(rules, { recursive: true });
    writeFileSync(join(rules, "waiting.md"), "---\nmatch: waiting\n---\nSystem steer provenance");
    const ruleAgent = await call("POST", "/v1/agents", { name: "System steer", plugin: "queue-owner", model: "fixture", cwd: ruleCwd });
    const ruleSent = await call("POST", `/v1/agents/${ruleAgent.id}/messages`, { text: "System steer trigger [wait-steer]" });
    const limit = Date.now() + 10_000;
    let systemSteer;
    while (Date.now() < limit) {
      const current = await call("GET", `/v1/agents/${ruleAgent.id}/transcript`);
      systemSteer = turnOf(current, ruleSent.message_id)?.items.find(item => item.type === "steer" && item.from?.kind === "notice" && item.read_at);
      if (systemSteer) break;
      await sleep(40);
    }
    assert.ok(systemSteer, "real rule insertion was read");
    await page.evaluate(`location.hash = ${JSON.stringify(`#/s/${ruleAgent.id}`)}`);
    await ready(`(() => { const e = document.querySelector('[data-steer="${systemSteer.message_id}"]'); return e?.innerText.includes('系统通知') && !e.querySelector('.bubble') && e.querySelector('[data-message-time=received]')?.dateTime === ${JSON.stringify(systemSteer.accepted_at)} && e.querySelector('[data-message-time=read]')?.dateTime === ${JSON.stringify(systemSteer.read_at)} && !e.querySelector('[data-message-time=completed]'); })()`, "system steer source and actual timestamps visible");
    assert.equal(await page.evaluate(`document.documentElement.scrollWidth <= innerWidth && document.querySelector('.convo').scrollWidth <= document.querySelector('.convo').clientWidth + 1`), true);
    assert.deepEqual(errors, [], "Chrome queue lifecycle errors");
    console.log(`[PASS] Real Hub queue lifecycle — ${web ? "Web" : "GUI"} ${width}px, 12 receipts, SSE reconnect, ordered executions, peer/notice provenance, steer times, deep links and terminal state`);
  } finally {
    await page?.close();
    await proxy?.close();
    await hub.stop();
  }
}
