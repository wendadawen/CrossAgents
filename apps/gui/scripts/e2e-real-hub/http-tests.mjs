import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash, randomUUID } from "node:crypto";
import { DatabaseSync } from "node:sqlite";
import { mkdirSync, writeFileSync } from "node:fs";
import { request as httpRequest } from "node:http";
import { join } from "node:path";
import { hubRequest, SAMPLE_PYTHON_SOURCE, sleep } from "./harness.mjs";

export async function createSoloFixture(hub, name = "AlphaRenamed") {
  const agentDir = join(hub.home, "agent-ws");
  mkdirSync(agentDir, { recursive: true });
  writeFileSync(join(agentDir, "sample.py"), SAMPLE_PYTHON_SOURCE, "utf8");
  const createAgentRes = await hubRequest(hub.port, "POST", "/v1/agents", {
    token: hub.token,
    body: { name, plugin: "claude", cwd: agentDir, topic: "Real-Hub 回归对话" },
  });
  assert.equal(createAgentRes.status, 201, `POST /v1/agents failed: ${createAgentRes.status} ${createAgentRes.text}`);
  const createdAgent = createAgentRes.json();
  return createdAgent;
}

/** Test 1 — Real SQLite + HTTP SSOT & Purified Routes */
export async function runTest1RealSqliteAndRoutes(hub) {
  // Unauthenticated request MUST be rejected with 401.
  const unauth = await hubRequest(hub.port, "GET", "/v1/info");
  assert.equal(unauth.status, 401, `Expected 401 without bearer token, got ${unauth.status}`);

  // Authoritative GET /v1/info from real SQLite store.
  const infoRes = await hubRequest(hub.port, "GET", "/v1/info", { token: hub.token });
  assert.equal(infoRes.status, 200, `GET /v1/info failed: ${infoRes.status} ${infoRes.text}`);
  const info = infoRes.json();
  assert.equal(info.api, "v4", `Expected api='v4', got ${JSON.stringify(info)}`);
  assert.equal(info.pid, hub.pid, `Expected info.pid=${hub.pid}, got ${info.pid}`);
  assert.ok(
    typeof info.hub_id === "string" && info.hub_id.trim().length > 0,
    `Expected persistent non-empty hub_id, got ${JSON.stringify(info)}`,
  );
  assert.deepEqual(
    info.summary,
    { waiting_count: 0, running_count: 0 },
    `Expected clean SQLite summary {waiting_count:0, running_count:0}, got ${JSON.stringify(info.summary)}`,
  );
  assert.ok(
    info.machine && typeof info.machine.hostname === "string" && info.machine.hostname.length > 0,
    `Expected non-empty machine.hostname, got ${JSON.stringify(info.machine)}`,
  );
  assert.ok(
    typeof info.machine.os === "string" && info.machine.os.length > 0,
    `Expected non-empty machine.os, got ${JSON.stringify(info.machine)}`,
  );

  // Deleted routes MUST return 404.
  for (const [method, path] of [
    ["GET", "/v1/nodes"],
    ["POST", "/v1/link/webrtc/offer"],
    ["POST", "/v1/devices/x/name"],
  ]) {
    const res = await hubRequest(hub.port, method, path, { token: hub.token, body: method === "POST" ? {} : undefined });
    assert.equal(res.status, 404, `Deleted ${method} ${path} must return 404, got ${res.status}`);
  }

  // Deleted DeviceKind field (kind) is rejected with 422 via deny_unknown_fields.
  const nodeDevRes = await hubRequest(hub.port, "POST", "/v1/devices", {
    token: hub.token,
    body: { name: "bad-node", kind: "node", level: "read" },
  });
  assert.equal(nodeDevRes.status, 422, `Deleted DeviceKind field must return 422, got ${nodeDevRes.status}`);

  // Paired Admin device cannot call POST /v1/shutdown (403); master token rejected on /v1/devices/self/name (403).
  const adminDevRes = await hubRequest(hub.port, "POST", "/v1/devices", {
    token: hub.token,
    body: { name: "e2e-admin-client", level: "admin", os: "macos" },
  });
  assert.equal(adminDevRes.status, 200);
  const adminDev = adminDevRes.json();
  const shutRes = await hubRequest(hub.port, "POST", "/v1/shutdown", { token: adminDev.token });
  assert.equal(shutRes.status, 403, `Paired admin device must get 403 on POST /v1/shutdown, got ${shutRes.status}`);

  const masterSelfRename = await hubRequest(hub.port, "POST", "/v1/devices/self/name", {
    token: hub.token,
    body: { name: "master" },
  });
  assert.equal(masterSelfRename.status, 403, `Master token must get 403 on /v1/devices/self/name, got ${masterSelfRename.status}`);

  const selfRenameOk = await hubRequest(hub.port, "POST", "/v1/devices/self/name", {
    token: adminDev.token,
    body: { name: "桌面主力机" },
  });
  assert.equal(selfRenameOk.status, 200, `Self-rename failed: ${selfRenameOk.status} ${selfRenameOk.text}`);
  assert.equal(selfRenameOk.json().name, "桌面主力机");
  await hubRequest(hub.port, "DELETE", `/v1/devices/${encodeURIComponent(adminDev.device.id)}`, { token: hub.token });

  // Create real agent, verify purged legacy fields, rename, and fetch unified transcript by immutable ID (0 404s).
  const createdAgent = await createSoloFixture(hub, "Alpha");
  assert.equal("profile" in createdAgent, false, "Agent JSON must omit deleted profile");
  assert.equal("role" in createdAgent, false, "Agent JSON must omit deleted role");
  assert.equal("node" in createdAgent, false, "Agent JSON must omit deleted node");

  const profileDelRes = await hubRequest(hub.port, "POST", `/v1/agents/${encodeURIComponent(createdAgent.id)}/profile`, {
    token: hub.token,
    body: { avatar: null, color: null },
  });
  assert.equal(profileDelRes.status, 404, `Deleted /profile route must return 404, got ${profileDelRes.status}`);

  const renameAgentRes = await hubRequest(hub.port, "POST", `/v1/agents/${encodeURIComponent(createdAgent.id)}/name`, {
    token: hub.token,
    body: { name: "AlphaRenamed" },
  });
  assert.equal(renameAgentRes.status, 200, `POST /v1/agents/{id}/name failed: ${renameAgentRes.status} ${renameAgentRes.text}`);
  const transcriptRes = await hubRequest(hub.port, "GET", `/v1/agents/${encodeURIComponent(createdAgent.id)}/transcript`, {
    token: hub.token,
  });
  assert.equal(transcriptRes.status, 200, `GET /v1/agents/{id}/transcript after rename failed: ${transcriptRes.status}`);
  const transcript = transcriptRes.json();
  assert.ok(Array.isArray(transcript.entries), `Unified transcript must have entries[], got ${transcriptRes.text}`);

  // Immutable-ID-only contract: mutable display name MUST return 404 (zero name-fallback lookup).
  const byNameRes = await hubRequest(hub.port, "GET", "/v1/agents/AlphaRenamed/transcript", {
    token: hub.token,
  });
  assert.equal(byNameRes.status, 404, `Mutable agent name lookup must return 404, got ${byNameRes.status}`);

  // Real directory listing endpoint GET /v1/dirs (both default and explicit temp probe dir).
  const defaultDirsRes = await hubRequest(hub.port, "GET", "/v1/dirs", { token: hub.token });
  assert.equal(defaultDirsRes.status, 200, `GET /v1/dirs failed: ${defaultDirsRes.status} ${defaultDirsRes.text}`);
  const defaultDirs = defaultDirsRes.json();
  assert.equal(typeof defaultDirs.path, "string", "GET /v1/dirs must return string path");
  assert.ok(Array.isArray(defaultDirs.dirs), "GET /v1/dirs must return dirs array");

  const probeDir = join(hub.home, "dirs-probe");
  mkdirSync(join(probeDir, "alpha-dir"), { recursive: true });
  mkdirSync(join(probeDir, "beta-dir"), { recursive: true });
  const probeDirsRes = await hubRequest(
    hub.port,
    "GET",
    `/v1/dirs?path=${encodeURIComponent(probeDir)}`,
    { token: hub.token },
  );
  assert.equal(probeDirsRes.status, 200, `GET /v1/dirs?path=... failed: ${probeDirsRes.status} ${probeDirsRes.text}`);
  const probeDirs = probeDirsRes.json();
  const dirNames = probeDirs.dirs.map((d) => d.name);
  assert.ok(
    dirNames.includes("alpha-dir") && dirNames.includes("beta-dir"),
    `Expected real subdirectories [alpha-dir, beta-dir], got ${JSON.stringify(dirNames)}`,
  );

  console.log(
    `[PASS] Real-Hub Test 1 — SQLite /v1/info SSOT (hub_id=${info.hub_id}, hostname=${info.machine.hostname}), 404 deleted routes, self-rename, 403 device shutdown, agent ID-keyed transcript`,
  );
  return { info, agent: createdAgent };
}

/** A deterministic command run, recorded as a driver event sequence in the real Hub store.
 * This deliberately starts at the persistence boundary; the Hub coalescer has its own live
 * publication regression. No HTTP response or SSE event is replaced by this fixture.
 */
export function createCommandLogFixture(hub, agent) {
  const script = `console.log('COMMAND_LOG_E2E_START'); for (let i = 0; i < 450; i++) console.log(i + ' ' + 'x'.repeat(150)); console.log('COMMAND_LOG_E2E_END'); process.exitCode = 7;`;
  const command = `${JSON.stringify(process.execPath)} -e ${JSON.stringify(script)}`;
  const run = spawnSync(process.execPath, ["-e", script], { encoding: "utf8", cwd: agent.cwd });
  assert.equal(run.status, 7);
  assert.ok(run.stdout.length > 64 * 1024, `Command output truncated (${run.stdout.length} bytes): ${run.stderr}`);
  assert.ok(run.stdout.endsWith("COMMAND_LOG_E2E_END\n"), "Command output must include its final marker");
  const message_id = randomUUID();
  const tool_call_id = randomUUID();
  const id = agent.id;
  const session_instance_id = randomUUID();
  const key = message_id => ({ agent_id: id, session_instance_id, message_id, vendor_call_id: tool_call_id });
  const call = key(message_id);
  const running = { state: "running" };
  const failed = { state: "terminal", outcome: { kind: "failed", evidence: { source: "vendor_exit", driver: "codex-native", code: run.status } } };
  const succeeded = { state: "terminal", outcome: { kind: "succeeded", evidence: { source: "vendor_exit_zero", driver: "codex-native" } } };
  const observation = (key, fields) => ["agent.tool_observed", { id, key, started: false, title: null, kind: null, lifecycle: null, output_delta: null, detail_snapshot: null, ...fields }];
  const auth = { token: hub.token };
  const path = `/v1/agents/${id}/transcript`;
  const append = (events) => {
    const db = new DatabaseSync(join(hub.home, "state.db"));
    try {
      db.exec("PRAGMA busy_timeout=5000; BEGIN IMMEDIATE");
      const insert = db.prepare("INSERT INTO events (id, ts, schema, type, data, agent_id, message_id) VALUES (?, ?, 1, ?, ?, ?, ?)");
      for (const [type, data] of events) {
        insert.run(randomUUID(), new Date().toISOString(), type, JSON.stringify(data), id, type === "agent.input" ? data.message_id : null);
      }
      db.exec("COMMIT");
    } finally {
      db.close();
    }
  };
  const prefixLength = Math.floor(run.stdout.length / 2);
  const prefix = run.stdout.slice(0, prefixLength);
  const suffix = run.stdout.slice(prefixLength);
  const begin = () => append([
    ["agent.input", { id, message_id, text: "Command log persistence regression", queued: false }],
    ["agent.turn_started", { id, message_id }],
    ["agent.tool_session", { id, session_instance_id, vendor_session_id: "fixture", message_id }],
    ["agent.tool_turn", { id, session_instance_id, message_id, vendor_turn_id: message_id }],
    observation(call, { started: true, title: "Run", kind: "execute", lifecycle: running }),
    observation(call, { detail_snapshot: { command, cwd: agent.cwd, changes: [] } }),
    observation(call, { output_delta: prefix }),
  ]);
  const laterMessage = randomUUID();
  const finish = () => append([
    observation(call, { started: true, title: "Repeated start", lifecycle: running }),
    observation(call, { output_delta: suffix }),
    observation(call, { detail_snapshot: { exit_code: run.status, output: run.stdout, result: "COMMAND_LOG_E2E_FINAL_REPORT\n", error: "Command exited with code 7", changes: [] } }),
    observation(call, { title: "Finished", lifecycle: failed }),
    observation(call, { title: "Late update", lifecycle: running }),
    ["agent.turn_completed", { id, message_id, stop_reason: "end_turn" }],
    ["agent.input", { id, message_id: laterMessage, text: "Later history page", queued: false }],
    ["agent.turn_started", { id, message_id: laterMessage }],
    ["agent.tool_turn", { id, session_instance_id, message_id: laterMessage, vendor_turn_id: laterMessage }],
    observation(key(laterMessage), { started: true, title: "Later command", kind: "execute", lifecycle: succeeded }),
    observation(key(laterMessage), { detail_snapshot: { command: "echo later", changes: [] } }),
    ["agent.turn_completed", { id, message_id: laterMessage, stop_reason: "end_turn" }],
  ]);
  return { begin, finish, run, command, message_id, tool_call_id, laterMessage, id, prefix, auth, path };
}

export async function verifyCommandLogPersistence(hub, agent) {
  const { begin, finish, run, command, message_id, laterMessage, id, prefix, auth, path } = createCommandLogFixture(hub, agent);
  const initial = await hubRequest(hub.port, "GET", path, auth);
  assert.equal(initial.status, 200);
  const cutoff = initial.json().last_seq;
  begin();
  const snapshot = await hubRequest(hub.port, "GET", `${path}?limit=1&slim=true`, auth);
  assert.equal(snapshot.status, 200);
  const activePage = snapshot.json();
  assert.equal(activePage.entries.length, 1);
  const activeTurn = activePage.entries[0];
  assert.equal(activeTurn.kind, "turn");
  assert.equal(activeTurn.message_id, message_id);
  const running = activeTurn.items[0];
  assert.equal(running.title, command);
  assert.equal(running.lifecycle.state, "running");
  assert.equal(running.output, prefix);
  assert.equal(running.detail.command, command);

  finish();
  const newest = await hubRequest(hub.port, "GET", `${path}?limit=1`, auth);
  assert.equal(newest.status, 200);
  const newestPage = newest.json();
  assert.equal(newestPage.has_more, true);
  assert.equal(newestPage.entries.length, 1);
  const latestTurn = newestPage.entries[0];
  assert.equal(latestTurn.kind, "turn");
  assert.equal(latestTurn.message_id, laterMessage);
  let before = latestTurn.seq;
  let olderTurn;
  let crossedLaterReceipt = false;
  // A receipt has its own entry and consumes a page. Advance by each actual
  // entry's exclusive seq cursor until the first command's execution is found.
  for (;;) {
    const older = await hubRequest(hub.port, "GET", `${path}?limit=1&before=${before}`, auth);
    assert.equal(older.status, 200);
    const page = older.json();
    assert.equal(page.entries.length, 1);
    const entry = page.entries[0];
    assert.ok(Number.isSafeInteger(entry.seq) && entry.seq < before, "History cursor strictly decreases");
    if (entry.kind === "turn" && entry.message_id === message_id) {
      olderTurn = entry;
      break;
    }
    if (entry.kind === "receipt" && entry.message_id === laterMessage) {
      const receipt = page.messages.find(message => message.message_id === laterMessage);
      assert.equal(receipt?.accepted_seq, entry.seq);
      assert.equal(receipt?.execution_seq, latestTurn.seq);
      crossedLaterReceipt = true;
    }
    assert.equal(page.has_more, true, "First command execution must exist on an older page");
    before = entry.seq;
  }
  assert.ok(crossedLaterReceipt, "Later receipt occupies its own page between the two executions");
  assert.equal(olderTurn.seq, activeTurn.seq, "Historical command preserves its execution anchor");
  assert.equal(olderTurn.items.length, 1);
  const restored = olderTurn.items[0];
  assert.equal(restored.output, run.stdout);
  assert.equal(restored.title, command);
  assert.equal(restored.detail.command, command);
  assert.equal(restored.detail.cwd, agent.cwd);
  assert.equal(restored.detail.exit_code, 7);
  assert.equal(restored.lifecycle.outcome.kind, "failed");
  assert.equal(restored.lifecycle.outcome.evidence.code, 7);
  assert.deepEqual(restored.key, running.key);
  const slim = await hubRequest(hub.port, "GET", `${path}?limit=1&before=${before}&slim=true`, auth);
  assert.equal(slim.status, 200);
  const slimPage = slim.json();
  assert.equal(slimPage.entries.length, 1);
  const slimTurn = slimPage.entries[0];
  assert.equal(slimTurn.kind, "turn");
  assert.equal(slimTurn.message_id, message_id);
  assert.equal(slimTurn.seq, olderTurn.seq);
  assert.equal(slimTurn.items.length, 1);
  assert.equal(slimTurn.items[0].has_detail, true);
  assert.deepEqual(slimTurn.items[0].lifecycle, restored.lifecycle);
  assert.deepEqual(slimTurn.items[0].key, restored.key);
  const detailPath = key => `/v1/agents/${key.agent_id}/turns/${key.message_id}/tools/${encodeURIComponent(key.vendor_call_id)}?target=key&session_instance_id=${key.session_instance_id}`;
  const detail = await hubRequest(hub.port, "GET", detailPath(restored.key), auth);
  assert.equal(detail.status, 200);
  assert.equal(detail.json().message_id, message_id);
  assert.deepEqual(detail.json().key, restored.key);
  assert.deepEqual(detail.json().lifecycle, restored.lifecycle);
  assert.deepEqual(detail.json().detail, restored.detail);
  assert.equal(detail.json().output, restored.output);
  const laterDetail = await hubRequest(hub.port, "GET", detailPath(latestTurn.items[0].key), auth);
  assert.equal(laterDetail.status, 200);
  assert.equal(laterDetail.json().message_id, laterMessage);
  assert.notDeepEqual(laterDetail.json().key, restored.key);
  assert.equal(laterDetail.json().lifecycle.outcome.kind, "succeeded");
  assert.equal(laterDetail.json().detail.command, "echo later");
  const replay = await hubRequest(hub.port, "GET", `/v1/events?since=${cutoff}&agent=${id}&follow=false`, auth);
  assert.equal(replay.status, 200);
  const events = replay.text.split("\n").filter((line) => line.startsWith("data: ")).map((line) => JSON.parse(line.slice(6)));
  const observations = events.filter(event => event.type === "agent.tool_observed" && event.data.key.message_id === message_id);
  assert.equal(observations.map(event => event.data.output_delta ?? "").join(""), restored.output);
  assert.deepEqual(observations.find(event => event.data.lifecycle?.state === "terminal").data.lifecycle, restored.lifecycle);
  console.log("[PASS] Real-Hub command log — real subprocess, SQLite active snapshot, complete historical page, lazy detail and SSE replay");
}

// Three real PDF image pages, ~15 MiB, with exact xref offsets and different visible colors.
function multiPagePdf() {
  const blocks = [Buffer.from("%PDF-1.4\n")];
  const offsets = [0];
  let length = blocks[0].length;
  const object = (parts) => {
    offsets.push(length);
    const bytes = Buffer.concat([Buffer.from(`${offsets.length - 1} 0 obj\n`), ...parts.map(p => Buffer.isBuffer(p) ? p : Buffer.from(p)), Buffer.from("\nendobj\n")]);
    blocks.push(bytes);
    length += bytes.length;
  };
  object(["<< /Type /Catalog /Pages 2 0 R >>"]);
  object(["<< /Type /Pages /Kids [3 0 R 6 0 R 9 0 R] /Count 3 >>"]);
  const colors = [[220, 30, 30], [30, 180, 30], [30, 30, 220]];
  const draw = "q 612 0 0 792 0 0 cm /Im0 Do Q\n";
  for (const [i, color] of colors.entries()) {
    const image = 4 + i * 3;
    object([`<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /XObject << /Im0 ${image} 0 R >> >> /Contents ${image + 1} 0 R >>`]);
    const pixels = Buffer.alloc(1024 * 1700 * 3, Buffer.from(color));
    object([`<< /Type /XObject /Subtype /Image /Width 1024 /Height 1700 /ColorSpace /DeviceRGB /BitsPerComponent 8 /Length ${pixels.length} >>\nstream\n`, pixels, "\nendstream"]);
    object([`<< /Length ${draw.length} >>\nstream\n${draw}endstream`]);
  }
  blocks.push(Buffer.from(`xref\n0 ${offsets.length}\n0000000000 65535 f \n${offsets.slice(1).map(offset => `${String(offset).padStart(10, "0")} 00000 n \n`).join("")}trailer\n<< /Size ${offsets.length} /Root 1 0 R >>\nstartxref\n${length}\n%%EOF\n`));
  return Buffer.concat(blocks);
}

export function seedPdfFixture(hub, agent) {
  const fileName = "large-multipage-report.pdf";
  const pdf = multiPagePdf();
  assert.ok(pdf.length > 14 * 1024 * 1024 && pdf.length < 16 * 1024 * 1024);
  writeFileSync(join(agent.cwd, fileName), pdf);
  writeFileSync(join(agent.cwd, "corrupt-report.pdf"), "%PDF-1.4\ninvalid document");
  const db = new DatabaseSync(join(hub.home, "state.db"));
  try {
    db.exec("PRAGMA busy_timeout=5000; BEGIN IMMEDIATE");
    const id = agent.id;
    const message_id = randomUUID();
    const insert = db.prepare("INSERT INTO events (id, ts, schema, type, data, agent_id, message_id) VALUES (?, ?, 1, ?, ?, ?, ?)");
    for (const [type, data] of [
      ["agent.input", { id, message_id, text: "PDF preview regression", queued: false }],
      ["agent.turn_started", { id, message_id }],
      ["agent.output", { id, stream: "text", text: `![${fileName}](${fileName})\n\n![corrupt-report.pdf](corrupt-report.pdf)` }],
      ["agent.turn_completed", { id, message_id, stop_reason: "end_turn" }],
    ]) {
      insert.run(randomUUID(), new Date().toISOString(), type, JSON.stringify(data), id, type === "agent.input" ? message_id : null);
    }
    db.exec("COMMIT");
  } finally {
    db.close();
  }
  return { fileName, pdf };
}

export async function verifyPdfMedia(hub, agent) {
  const { fileName, pdf } = seedPdfFixture(hub, agent);
  const path = `/v1/agents/${agent.id}/files/media?path=${encodeURIComponent(fileName)}`;
  assert.equal((await hubRequest(hub.port, "GET", path)).status, 401);
  const device = await hubRequest(hub.port, "POST", "/v1/devices", {
    token: hub.token, body: { name: "pdf-read-client", level: "read", os: "android" },
  });
  assert.equal(device.status, 200);
  const paired = device.json();
  try {
    const digest = createHash("sha256");
    const limit = 3 * 1024 * 1024;
    let offset = 0;
    let chunks = 0;
    while (offset < pdf.length) {
      const response = await hubRequest(hub.port, "GET", `${path}&offset=${offset}&limit=${limit}`, { token: paired.token });
      assert.equal(response.status, 200);
      const chunk = response.json();
      assert.equal(chunk.offset, offset);
      assert.equal(chunk.size, pdf.length);
      assert.equal(chunk.mime, "application/pdf");
      assert.equal(chunk.kind, "pdf");
      const bytes = Buffer.from(chunk.data, "base64");
      assert.ok(bytes.length > 0 && bytes.length <= limit);
      offset += bytes.length;
      chunks++;
      digest.update(bytes);
      assert.equal(chunk.eof, offset === pdf.length);
    }
    assert.equal(chunks, Math.ceil(pdf.length / limit));
    assert.equal(digest.digest("hex"), createHash("sha256").update(pdf).digest("hex"));
  } finally {
    await hubRequest(hub.port, "DELETE", `/v1/devices/${paired.device.id}`, { token: hub.token });
  }
  console.log(`[PASS] Real-Hub ${pdf.length} byte 3-page PDF — authenticated chunk sizes, offsets, EOF and SHA-256`);
}

/** Test 2 — Real Device Issue -> Live SSE -> Real Revoke -> Instant `device.revoked` + Immediate EOF + `401` */
export async function runTest2LiveSseRevocation(hub) {
  const createdRes = await hubRequest(hub.port, "POST", "/v1/devices", {
    token: hub.token,
    body: {
      name: "e2e-real-sse-device",
      level: "read",
      os: process.platform === "darwin" ? "macos" : "linux",
    },
  });
  assert.equal(createdRes.status, 200, `POST /v1/devices failed: ${createdRes.status} ${createdRes.text}`);
  const created = createdRes.json();
  assert.ok(created.device?.id, "Created device must have an id");
  assert.ok(
    typeof created.token === "string" && created.token.startsWith("cad_"),
    `Expected cad_* device token, got ${created.token}`,
  );

  // Confirm the newly issued device token works before revocation.
  const preInfo = await hubRequest(hub.port, "GET", "/v1/info", { token: created.token });
  assert.equal(preInfo.status, 200, `Issued device token should access /v1/info before revoke, got ${preInfo.status}`);

  // Open a real persistent HTTP SSE connection using the issued device token.
  let sseRaw = "";
  let sseReq = null;
  const sseConnected = new Promise((resolveConn, rejectConn) => {
    sseReq = httpRequest(
      {
        hostname: "127.0.0.1",
        port: hub.port,
        method: "GET",
        path: "/v1/events?live=true",
        headers: {
          authorization: `Bearer ${created.token}`,
          accept: "text/event-stream",
        },
        agent: false,
      },
      (res) => {
        const ct = String(res.headers["content-type"] || "");
        if (res.statusCode !== 200 || !ct.includes("text/event-stream")) {
          rejectConn(new Error(`Expected 200 text/event-stream, got ${res.statusCode} (${ct})`));
          res.resume();
          return;
        }
        const eof = new Promise((resolveEof, rejectEof) => {
          res.on("data", (chunk) => {
            sseRaw += chunk.toString("utf8");
          });
          res.on("end", () => resolveEof(Date.now()));
          res.on("error", rejectEof);
        });
        resolveConn({ res, eof });
      },
    );
    sseReq.on("error", rejectConn);
    sseReq.end();
  });

  const { eof } = await Promise.race([
    sseConnected,
    sleep(5_000).then(() => {
      throw new Error("Timed out waiting for real Hub SSE headers");
    }),
  ]);

  try {
    // Revoke the device via admin auth while its SSE stream is open.
    const revokeStart = Date.now();
    const revokeRes = await hubRequest(
      hub.port,
      "DELETE",
      `/v1/devices/${encodeURIComponent(created.device.id)}`,
      { token: hub.token },
    );
    assert.equal(
      revokeRes.status,
      200,
      `DELETE /v1/devices/${created.device.id} failed: ${revokeRes.status} ${revokeRes.text}`,
    );
    const revokedDevice = revokeRes.json();
    assert.equal(revokedDevice.id, created.device.id);
    assert.equal("revoked_at" in revokedDevice, false, "Deleted Device::revoked_at must not appear on wire");

    // Assert real SSE stream delivers `device.revoked` AND reaches EOF within 3 seconds.
    const eofAt = await Promise.race([
      eof,
      sleep(3_000).then(() => {
        throw new Error(
          `Real SSE stream did not reach EOF within 3s after revoke. Received so far:\n${sseRaw}`,
        );
      }),
    ]);
    const elapsedMs = eofAt - revokeStart;

    assert.ok(
      sseRaw.includes("event: device.revoked"),
      `SSE payload must include 'event: device.revoked', got:\n${sseRaw}`,
    );
    const parsedEvents = sseRaw
      .split(/\r?\n/)
      .filter((line) => line.startsWith("data:"))
      .map((line) => {
        try {
          return JSON.parse(line.slice("data:".length).trim());
        } catch {
          return null;
        }
      })
      .filter(Boolean);
    assert.ok(
      parsedEvents.some(
        (ev) => ev.type === "device.revoked" && ev.data?.device?.id === created.device.id,
      ),
      `Parsed SSE events must include device.revoked for ${created.device.id}, got ${JSON.stringify(parsedEvents)}`,
    );

    // Follow-up requests with the revoked token MUST immediately return HTTP 401.
    const afterInfo = await hubRequest(hub.port, "GET", "/v1/info", { token: created.token });
    assert.equal(
      afterInfo.status,
      401,
      `Revoked device token must get 401 on /v1/info, got ${afterInfo.status}`,
    );
    const afterEvents = await hubRequest(hub.port, "GET", "/v1/events?live=true", {
      token: created.token,
    });
    assert.equal(
      afterEvents.status,
      401,
      `Revoked device token must get 401 on /v1/events, got ${afterEvents.status}`,
    );

    // Hard-deleted from active device list.
    const listRes = await hubRequest(hub.port, "GET", "/v1/devices", { token: hub.token });
    assert.equal(listRes.status, 200);
    assert.equal(
      listRes.json().devices.some((d) => d.id === created.device.id),
      false,
      "Revoked device must not remain in GET /v1/devices",
    );

    console.log(
      `[PASS] Real-Hub Test 2 — Device issue -> live SSE -> DELETE revoke -> device.revoked + EOF (${elapsedMs}ms) + 401`,
    );
  } finally {
    sseReq?.destroy();
  }
}
