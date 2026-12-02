// Real-Hub E2E regression for CrossAgents:
// Spawns a REAL compiled `crossagents` Hub server binary (real SQLite + real HTTP + real SSE)
// in an isolated temp CROSSAGENTS_HOME and drives BOTH direct HTTP/SSE contract checks AND
// real Headless Chrome (CDP) against the real built `apps/gui/dist` frontend — ZERO mocked Hub replies.
//
// Usage:
//   CROSSAGENTS_BIN=./target/debug/crossagents npm --prefix apps/gui run test:e2e:real-hub
//   E2E_AUTO_BUILD=1 npm --prefix apps/gui run test:e2e:real-hub

import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { createServer as createHttpServer, request as httpRequest } from "node:http";
import { tmpdir } from "node:os";
import { extname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { launchCdpBrowser } from "./cdp-browser.mjs";
import {
  SAMPLE_PYTHON_SOURCE,
  verifyApiVersionMismatchRecovery,
  verifySessionUxAndFloatingViewer,
} from "./e2e-real-hub-checks.mjs";

const guiRoot = fileURLToPath(new URL("../", import.meta.url));
const repoRoot = resolve(guiRoot, "../..");
const distDir = join(guiRoot, "dist");
const exeName = process.platform === "win32" ? "crossagents.exe" : "crossagents";
const noSandbox = Boolean(process.env.CA_SHOT_NO_SANDBOX || process.env.CI);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

const MIME = {
  ".html": "text/html; charset=utf-8",
  ".js": "application/javascript; charset=utf-8",
  ".mjs": "application/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".json": "application/json; charset=utf-8",
  ".svg": "image/svg+xml",
  ".png": "image/png",
  ".woff2": "font/woff2",
  ".woff": "font/woff",
  ".webmanifest": "application/manifest+json",
};

function isExecutableFile(p) {
  return Boolean(p && existsSync(p) && statSync(p).isFile());
}

function resolveHubBinary() {
  const override = (process.env.CROSSAGENTS_BIN || "").trim();
  if (override) {
    // Support paths relative to either process.cwd() (e.g. apps/gui) or repo root
    // (`CROSSAGENTS_BIN=./target/debug/crossagents npm --prefix apps/gui run test:e2e:real-hub`).
    const candidates = [resolve(process.cwd(), override), resolve(repoRoot, override)];
    for (const candidate of candidates) {
      if (isExecutableFile(candidate)) return candidate;
    }
    throw new Error(
      `CROSSAGENTS_BIN='${override}' not found (checked: ${candidates.join(", ")}).\n` +
        `Build it first with:\n  cargo build -p crossagents-cli --bin crossagents --locked`,
    );
  }

  const targetDir = (process.env.CARGO_TARGET_DIR || "").trim();
  const candidates = [];
  if (targetDir) {
    candidates.push(
      resolve(repoRoot, targetDir, "debug", exeName),
      resolve(repoRoot, targetDir, "release", exeName),
    );
  }
  candidates.push(
    resolve(repoRoot, "target", "debug", exeName),
    resolve(repoRoot, "target", "release", exeName),
  );
  for (const candidate of candidates) {
    if (isExecutableFile(candidate)) return candidate;
  }

  if (process.env.E2E_AUTO_BUILD === "1") {
    console.log("E2E_AUTO_BUILD=1: building crossagents binary...");
    const built = spawnSync(
      "cargo",
      ["build", "-p", "crossagents-cli", "--bin", "crossagents", "--locked"],
      { cwd: repoRoot, stdio: "inherit" },
    );
    if (built.status !== 0) {
      throw new Error(`cargo build failed with exit code ${built.status}`);
    }
    for (const candidate of candidates) {
      if (isExecutableFile(candidate)) return candidate;
    }
  }

  throw new Error(
    `Compiled crossagents binary not found (checked: ${candidates.join(", ")}).\n` +
      `Build it first with:\n  cargo build -p crossagents-cli --bin crossagents --locked\n` +
      `or set CROSSAGENTS_BIN=/path/to/crossagents (or E2E_AUTO_BUILD=1).`,
  );
}

function ensureBuiltGui() {
  const indexHtml = join(distDir, "index.html");
  if (!existsSync(indexHtml)) {
    throw new Error(
      `Missing built GUI bundle at ${indexHtml}.\n` +
        `Build it first with:\n  npm --prefix apps/gui run build`,
    );
  }
}

/** Direct loopback HTTP client to the real Hub (never uses HTTP_PROXY / keep-alive leaks). */
function hubRequest(port, method, path, { token, body, headers = {}, timeoutMs = 10_000 } = {}) {
  return new Promise((resolveReq, rejectReq) => {
    const payload = body === undefined ? null : typeof body === "string" ? body : JSON.stringify(body);
    const reqHeaders = { ...headers };
    if (token) reqHeaders.authorization = `Bearer ${token}`;
    if (payload !== null && !reqHeaders["content-type"]) {
      reqHeaders["content-type"] = "application/json";
    }
    if (payload !== null) {
      reqHeaders["content-length"] = String(Buffer.byteLength(payload));
    }

    const req = httpRequest(
      {
        hostname: "127.0.0.1",
        port,
        method,
        path,
        headers: reqHeaders,
        agent: false,
      },
      (res) => {
        const chunks = [];
        res.on("data", (c) => chunks.push(c));
        res.on("end", () => {
          clearTimeout(timer);
          const text = Buffer.concat(chunks).toString("utf8");
          resolveReq({
            status: res.statusCode ?? 0,
            headers: res.headers,
            text,
            json() {
              return JSON.parse(text);
            },
          });
        });
        res.on("error", (err) => {
          clearTimeout(timer);
          rejectReq(err);
        });
      },
    );

    const timer = setTimeout(() => {
      req.destroy(new Error(`HTTP ${method} ${path} timed out after ${timeoutMs}ms`));
    }, timeoutMs);

    req.on("error", (err) => {
      clearTimeout(timer);
      rejectReq(err);
    });
    if (payload !== null) req.write(payload);
    req.end();
  });
}

function appendRing(buf, chunk, maxBytes = 32_768) {
  const next = buf + chunk.toString("utf8");
  return next.length > maxBytes ? next.slice(next.length - maxBytes) : next;
}

async function waitForExit(child, timeoutMs) {
  if (child.exitCode !== null || child.signalCode !== null) return true;
  return new Promise((resolveExit) => {
    const timer = setTimeout(() => {
      child.off("exit", onExit);
      resolveExit(false);
    }, timeoutMs);
    const onExit = () => {
      clearTimeout(timer);
      resolveExit(true);
    };
    child.once("exit", onExit);
  });
}

async function startRealHub(binPath) {
  const home = mkdtempSync(join(tmpdir(), "crossagents-real-hub-e2e-"));
  writeFileSync(
    join(home, "config.toml"),
    [
      "# Hermetic Real-Hub E2E config: ephemeral loopback port, no external vendor probes.",
      "[hub]",
      "port = 0",
      "runtime_hosts = false",
      "event_log = false",
      "",
      "[accounts]",
      "detect = false",
      "",
    ].join("\n"),
    "utf8",
  );

  const env = { ...process.env, CROSSAGENTS_HOME: home, RUST_LOG: process.env.RUST_LOG || "info" };
  delete env.CROSSAGENTS_HUB_HOME;

  const child = spawn(binPath, ["hub", "run"], {
    cwd: repoRoot,
    env,
    stdio: ["ignore", "pipe", "pipe"],
  });

  let stdout = "";
  let stderr = "";
  child.stdout?.on("data", (c) => {
    stdout = appendRing(stdout, c);
  });
  child.stderr?.on("data", (c) => {
    stderr = appendRing(stderr, c);
  });

  let port = 0;
  let pid = child.pid;
  let token = "";
  let stopped = false;

  const formatLogs = () =>
    `\n--- real crossagents hub stdout ---\n${stdout || "(empty)"}\n--- real crossagents hub stderr ---\n${stderr || "(empty)"}\n`;

  const stop = async () => {
    if (stopped) return;
    stopped = true;
    try {
      if (child.exitCode === null && child.signalCode === null) {
        if (port > 0 && token) {
          await hubRequest(port, "POST", "/v1/shutdown?stop_agents=true", {
            token,
            timeoutMs: 2_000,
          }).catch(() => {});
        }
        if (!(await waitForExit(child, 3_000))) {
          try {
            child.kill("SIGTERM");
          } catch {
            // Already exited.
          }
          if (!(await waitForExit(child, 2_000))) {
            try {
              child.kill("SIGKILL");
            } catch {
              // Already exited.
            }
            await waitForExit(child, 1_000);
          }
        }
      }
    } finally {
      for (let i = 0; i < 6; i++) {
        try {
          rmSync(home, { recursive: true, force: true });
          break;
        } catch {
          await sleep(100);
        }
      }
    }
  };

  try {
    const deadline = Date.now() + 15_000;
    const hubFilePath = join(home, "hub.json");
    const tokenPath = join(home, "token");

    while (Date.now() < deadline) {
      if (child.exitCode !== null || child.signalCode !== null) {
        throw new Error(
          `Real crossagents hub exited prematurely (code=${child.exitCode}, signal=${child.signalCode})${formatLogs()}`,
        );
      }

      if (existsSync(hubFilePath) && existsSync(tokenPath)) {
        try {
          const hubJson = JSON.parse(readFileSync(hubFilePath, "utf8"));
          const rawToken = readFileSync(tokenPath, "utf8").trim();
          if (Number.isInteger(hubJson.port) && hubJson.port > 0 && rawToken) {
            port = hubJson.port;
            pid = hubJson.pid;
            token = rawToken;
            const probe = await hubRequest(port, "GET", "/v1/info", { token, timeoutMs: 2_000 });
            if (probe.status === 200) {
              return { home, port, pid, token, child, stop, formatLogs };
            }
          }
        } catch {
          // Hub may still be finishing startup.
        }
      }
      await sleep(50);
    }

    throw new Error(`Timed out waiting 15s for real crossagents hub /v1/info readiness${formatLogs()}`);
  } catch (err) {
    await stop();
    throw err;
  }
}

/**
 * Serves built `apps/gui/dist` on 127.0.0.1:0 and transparently reverse-proxies `/v1/*`
 * (including live SSE `/v1/events`) straight to the REAL `crossagents` Hub with its Bearer token.
 * Mirrors `hubProxy()` in `apps/gui/vite.config.ts` — zero mocked endpoints.
 */
async function startGuiProxyServer(hubPort, hubToken, { overrideApiVersion } = {}) {
  const activeProxies = new Set();

  const server = createHttpServer((req, res) => {
    const rawUrl = req.url || "/";
    if (rawUrl === "/v1" || rawUrl.startsWith("/v1/") || rawUrl.startsWith("/v1?")) {
      const headers = { authorization: `Bearer ${hubToken}` };
      for (const name of ["content-type", "accept", "last-event-id"]) {
        const value = req.headers[name];
        if (typeof value === "string") headers[name] = value;
      }

      const upstreamReq = httpRequest(
        {
          hostname: "127.0.0.1",
          port: hubPort,
          method: req.method,
          path: rawUrl,
          headers,
          agent: false,
        },
        (upstreamRes) => {
          const outHeaders = {
            "content-type": upstreamRes.headers["content-type"] || "application/octet-stream",
            "cache-control": "no-cache",
          };
          if (overrideApiVersion && req.method === "GET" && rawUrl.split("?")[0] === "/v1/info") {
            const chunks = [];
            upstreamRes.on("data", (c) => chunks.push(c));
            upstreamRes.on("end", () => {
              let body = Buffer.concat(chunks).toString("utf8");
              try {
                const parsed = JSON.parse(body);
                parsed.api = overrideApiVersion;
                body = JSON.stringify(parsed);
              } catch {
                // Keep original payload if non-JSON.
              }
              res.writeHead(upstreamRes.statusCode ?? 502, outHeaders);
              res.end(body);
            });
            upstreamRes.on("error", () => res.destroy());
            return;
          }
          res.writeHead(upstreamRes.statusCode ?? 502, outHeaders);
          res.flushHeaders();
          upstreamRes.pipe(res);
          upstreamRes.on("error", () => res.destroy());
        },
      );

      const entry = { req, res, upstreamReq };
      activeProxies.add(entry);
      const cleanup = () => activeProxies.delete(entry);
      res.on("close", () => {
        cleanup();
        if (!upstreamReq.destroyed) upstreamReq.destroy();
      });
      upstreamReq.on("close", cleanup);
      upstreamReq.on("error", (err) => {
        cleanup();
        if (!res.headersSent) {
          res.writeHead(502, { "content-type": "application/json" });
          res.end(JSON.stringify({ error: { code: "internal", message: String(err) } }));
        } else {
          res.destroy();
        }
      });

      if (req.method === "GET" || req.method === "HEAD") {
        upstreamReq.end();
      } else {
        req.pipe(upstreamReq);
      }
      return;
    }

    const reqPath = rawUrl.split("?")[0];
    const rel = reqPath === "/" ? "index.html" : reqPath.replace(/^\/+/, "");
    const filePath = resolve(distDir, rel);
    if (!filePath.startsWith(distDir) || !existsSync(filePath) || !statSync(filePath).isFile()) {
      if (reqPath === "/favicon.ico") {
        res.writeHead(204);
        res.end();
        return;
      }
      res.writeHead(404);
      res.end("not found");
      return;
    }
    const ext = extname(filePath);
    res.writeHead(200, { "content-type": MIME[ext] || "application/octet-stream" });
    res.end(readFileSync(filePath));
  });

  await new Promise((ok) => server.listen(0, "127.0.0.1", ok));
  const { port } = server.address();
  return {
    url: `http://127.0.0.1:${port}`,
    close: async () => {
      for (const entry of [...activeProxies]) {
        try {
          entry.upstreamReq.destroy();
        } catch {
          // Ignore.
        }
        try {
          entry.res.destroy();
        } catch {
          // Ignore.
        }
      }
      activeProxies.clear();
      server.closeAllConnections?.();
      await new Promise((ok) => server.close(ok));
    },
  };
}

function assertNoLegacyCopy(text, context) {
  for (const banned of ["中心", "远端执行节点", "满血", "这一轮", "收起分类", "展开分类", "主机与连接", "当前主机与设备"]) {
    assert.equal(
      text.includes(banned),
      false,
      `[${context}] Rendered DOM must not contain legacy copy '${banned}'`,
    );
  }
}

async function waitUntil(page, expr, label, timeoutMs = 15_000, consoleErrors = []) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const val = await page.evaluate(expr);
    if (val) return val;
    await sleep(40);
  }
  const snippet = await page
    .evaluate("document.body ? document.body.innerText.slice(0, 500) : '<no body>'")
    .catch(() => "<eval failed>");
  const errs = consoleErrors.length ? `\nConsole errors:\n${consoleErrors.join("\n")}` : "";
  throw new Error(`Timed out waiting for: ${label}\nExpression: ${expr}\nVisible text:\n${snippet}${errs}`);
}

/** Test 1 — Real SQLite + HTTP SSOT & Purified Routes */
async function runTest1RealSqliteAndRoutes(hub) {
  // Unauthenticated request MUST be rejected with 401.
  const unauth = await hubRequest(hub.port, "GET", "/v1/info");
  assert.equal(unauth.status, 401, `Expected 401 without bearer token, got ${unauth.status}`);

  // Authoritative GET /v1/info from real SQLite store.
  const infoRes = await hubRequest(hub.port, "GET", "/v1/info", { token: hub.token });
  assert.equal(infoRes.status, 200, `GET /v1/info failed: ${infoRes.status} ${infoRes.text}`);
  const info = infoRes.json();
  assert.equal(info.api, "v3", `Expected api='v3', got ${JSON.stringify(info)}`);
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

  // DeviceKind::Node is deleted -> 422.
  const nodeDevRes = await hubRequest(hub.port, "POST", "/v1/devices", {
    token: hub.token,
    body: { name: "bad-node", kind: "node", level: "read" },
  });
  assert.equal(nodeDevRes.status, 422, `Deleted DeviceKind::Node must return 422, got ${nodeDevRes.status}`);

  // Paired Admin device cannot call POST /v1/shutdown (403); master token rejected on /v1/devices/self/name (403).
  const adminDevRes = await hubRequest(hub.port, "POST", "/v1/devices", {
    token: hub.token,
    body: { name: "e2e-admin-client", kind: "client", level: "admin", os: "macos" },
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
  const agentDir = join(hub.home, "agent-ws");
  mkdirSync(agentDir, { recursive: true });
  writeFileSync(join(agentDir, "sample.py"), SAMPLE_PYTHON_SOURCE, "utf8");
  const createAgentRes = await hubRequest(hub.port, "POST", "/v1/agents", {
    token: hub.token,
    body: { name: "Alpha", plugin: "claude", cwd: agentDir, topic: "Real-Hub 回归对话" },
  });
  assert.equal(createAgentRes.status, 201, `POST /v1/agents failed: ${createAgentRes.status} ${createAgentRes.text}`);
  const createdAgent = createAgentRes.json();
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

/** Test 2 — Real Device Issue -> Live SSE -> Real Revoke -> Instant `device.revoked` + Immediate EOF + `401` */
async function runTest2LiveSseRevocation(hub) {
  const createdRes = await hubRequest(hub.port, "POST", "/v1/devices", {
    token: hub.token,
    body: {
      name: "e2e-real-sse-device",
      kind: "client",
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
    assert.ok(revokedDevice.revoked_at, "Revoked device response must include revoked_at");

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

/** Test 3 — Real Headless Chrome DOM (Desktop 1280x800 + Mobile 390x844) against REAL Hub */
async function runTest3RealChromeDom(hub, initialInfo, agent) {
  const uiSrv = await startGuiProxyServer(hub.port, hub.token);
  const consoleErrors = [];
  const page = await launchCdpBrowser({
    width: 1280,
    height: 800,
    noSandbox,
    onConsoleError: (msg) => {
      consoleErrors.push(msg);
      console.error("[real-hub chrome console.error]", msg);
    },
  });

  try {
    // Capture uncaught page errors and unhandled promise rejections (NO mocks or bridge stubs).
    await page.send("Page.addScriptToEvaluateOnNewDocument", {
      source: `(() => {
        window.__REAL_HUB_PAGE_ERRORS__ = [];
        window.addEventListener("error", (ev) => {
          const msg = "PAGE_ERROR: " + ev.message + (ev.error?.stack ? " " + ev.error.stack : "");
          window.__REAL_HUB_PAGE_ERRORS__.push(msg);
          console.error(msg);
        });
        window.addEventListener("unhandledrejection", (ev) => {
          const msg = "UNHANDLED_REJECTION: " + String(ev.reason);
          window.__REAL_HUB_PAGE_ERRORS__.push(msg);
          console.error(msg);
        });
      })();`,
    });

    // Load #/settings/device directly from real built GUI + real Hub backend.
    await page.navigate(`${uiSrv.url}/#/settings/device`);
    await waitUntil(
      page,
      `(() => {
        const row = document.querySelector('[data-role="hub"]');
        const txt = row?.innerText || "";
        return txt.includes(${JSON.stringify(initialInfo.machine.hostname)}) && txt.includes("当前主机");
      })()`,
      "Real Hub row loaded on #/settings/device",
      15_000,
      consoleErrors,
    );

    // Assert Settings nav renders exact 4 canonical pages under 连接与Hub, sits flush-left beside the sidebar,
    // and removes deleted Git / Notes / Hub pages & 收起分类 button.
    const settingsLayout = await page.evaluate(`(() => {
      const nav = document.querySelector('nav[aria-label="设置分类"]');
      const list = document.querySelector('.frame-list');
      const items = [...document.querySelectorAll('nav button, [class*="nav"] button')]
        .map((b) => b.textContent?.trim() || "")
        .filter((t) => ["我的连接", "我的Hub", "主机与连接", "当前主机与设备", "AI 服务与用量", "偏好与关于", "Git", "团队笔记", "Hub"].includes(t));
      const navRect = nav?.getBoundingClientRect();
      const listRect = list?.getBoundingClientRect();
      return {
        items,
        navText: nav?.innerText || "",
        gapPx: navRect && listRect ? Math.round(navRect.left - listRect.right) : null,
      };
    })()`);
    assert.deepEqual(
      settingsLayout.items,
      ["我的连接", "我的Hub", "AI 服务与用量", "偏好与关于"],
      `Expected exact 4 Settings pages, got ${JSON.stringify(settingsLayout.items)}`,
    );
    assert.ok(
      settingsLayout.navText.includes("连接与Hub"),
      `Expected Settings group label '连接与Hub', got: ${settingsLayout.navText}`,
    );
    assert.ok(
      settingsLayout.gapPx !== null && settingsLayout.gapPx >= -2 && settingsLayout.gapPx <= 24,
      `Settings nav must sit flush-left next to sidebar without dead gap, got gapPx=${settingsLayout.gapPx}`,
    );
    assertNoLegacyCopy(await page.evaluate("document.body.innerText"), "#/settings/device (initial)");

    // Click `改名` and submit "Real-Hub-Alpha" against the real Hub (`POST /v1/hub/name`).
    await page.evaluate(`(() => {
      const row = document.querySelector('[data-role="hub"]');
      const btn = [...row.querySelectorAll('button')].find((b) => b.textContent.trim() === '改名');
      if (!btn) throw new Error('Missing 改名 button on [data-role="hub"]');
      btn.click();
    })()`);
    await waitUntil(
      page,
      '!!document.querySelector(\'[data-role="hub"] input\')',
      "Hub rename input opened",
      10_000,
      consoleErrors,
    );
    await page.evaluate(`(() => {
      const input = document.querySelector('[data-role="hub"] input');
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
      setter.call(input, 'Real-Hub-Alpha');
      input.dispatchEvent(new Event('input', { bubbles: true }));
    })()`);
    await sleep(50);
    await page.evaluate(`document.querySelector('[data-role="hub"] button[type="submit"]').click()`);
    await waitUntil(
      page,
      `(() => {
        const row = document.querySelector('[data-role="hub"]');
        return !row?.querySelector('input') && (row?.innerText || '').includes('Real-Hub-Alpha');
      })()`,
      "Rendered DOM on #/settings/device updated to Real-Hub-Alpha",
      15_000,
      consoleErrors,
    );

    // Assert real Hub HTTP API & persisted machine.json keep identical hub_id and reflect "Real-Hub-Alpha".
    const renamedInfoRes = await hubRequest(hub.port, "GET", "/v1/info", { token: hub.token });
    assert.equal(renamedInfoRes.status, 200);
    const renamedInfo = renamedInfoRes.json();
    assert.equal(renamedInfo.hub_id, initialInfo.hub_id, "hub_id must remain immutable across Hub rename");
    assert.equal(
      renamedInfo.machine?.hostname,
      "Real-Hub-Alpha",
      `Expected real GET /v1/info machine.hostname === 'Real-Hub-Alpha', got ${renamedInfoRes.text}`,
    );
    const persistedMachine = JSON.parse(readFileSync(join(hub.home, "machine.json"), "utf8"));
    assert.equal(persistedMachine.name, "Real-Hub-Alpha", "machine.json must persist Real-Hub-Alpha");
    assert.equal(persistedMachine.id, initialInfo.hub_id, "machine.json must persist immutable hub_id");

    // Verify live real-Hub SSE device.created -> self-rename device.updated -> device.revoked without reload,
    // AND assert authorized client rows do NOT render an admin "改名" button.
    const liveDevRes = await hubRequest(hub.port, "POST", "/v1/devices", {
      token: hub.token,
      body: { name: "Real-SSE-Phone", kind: "client", level: "read", os: "ios" },
    });
    assert.equal(liveDevRes.status, 200);
    const liveDev = liveDevRes.json();
    await waitUntil(
      page,
      'document.body.innerText.includes("Real-SSE-Phone")',
      "Real SSE device.created propagated to Chrome DOM",
      10_000,
      consoleErrors,
    );
    const devRowHasRename = await page.evaluate(`(() => {
      const rows = [...document.querySelectorAll('.device-row:not([data-role="hub"])')];
      return rows.some((r) => [...r.querySelectorAll('button')].some((b) => b.textContent.trim() === '改名'));
    })()`);
    assert.equal(devRowHasRename, false, "Authorized client rows must NOT render admin 改名 button");

    const selfRenameRes = await hubRequest(hub.port, "POST", "/v1/devices/self/name", {
      token: liveDev.token,
      body: { name: "我的 iPhone Pro" },
    });
    assert.equal(selfRenameRes.status, 200);
    await waitUntil(
      page,
      'document.body.innerText.includes("我的 iPhone Pro")',
      "Real SSE device.updated from self-rename propagated to Chrome DOM",
      10_000,
      consoleErrors,
    );

    const liveRevokeRes = await hubRequest(
      hub.port,
      "DELETE",
      `/v1/devices/${encodeURIComponent(liveDev.device.id)}`,
      { token: hub.token },
    );
    assert.equal(liveRevokeRes.status, 200);
    await waitUntil(
      page,
      '!document.body.innerText.includes("我的 iPhone Pro")',
      "Real SSE device.revoked removed row from Chrome DOM",
      10_000,
      consoleErrors,
    );

    // Navigate across #/, #/s/<agent.id>, and all 4 canonical settings pages; verify zero legacy/deleted surfaces.
    for (const [hash, readyExpr] of [
      ["#/", '!!document.querySelector(".home-composer")'],
      [`#/s/${encodeURIComponent(agent.id)}`, 'document.body.innerText.includes("Real-Hub 回归对话") || document.body.innerText.includes("AlphaRenamed")'],
      ["#/settings/hosts", '!!document.querySelector(".settings-section")'],
      [
        "#/settings/device",
        'Boolean(document.querySelector(\'[data-role="hub"]\')?.innerText?.includes("Real-Hub-Alpha"))',
      ],
      ["#/settings/services", '!!document.querySelector(".services-page")'],
      ["#/settings/preferences", 'document.body.innerText.includes("关于")'],
    ]) {
      await page.evaluate(`location.hash = ${JSON.stringify(hash)}`);
      await waitUntil(page, readyExpr, `wide page ${hash} ready`, 15_000, consoleErrors);
      const bodyText = await page.evaluate("document.body.innerText");
      assertNoLegacyCopy(bodyText, `wide ${hash}`);
      if (hash.startsWith("#/s/")) {
        for (const bannedUi of ["自定义规则", "改动与文件", "名片"]) {
          assert.equal(bodyText.includes(bannedUi), false, `[wide ${hash}] Deleted UI '${bannedUi}' must not appear`);
        }
        const leakedNarrowBack = await page.evaluate(`(() => {
          return [...document.querySelectorAll('.ca-only-narrow')].some((el) => getComputedStyle(el).display !== 'none');
        })()`);
        assert.equal(leakedNarrowBack, false, `[wide ${hash}] Mobile-only back arrow (.ca-only-narrow) must stay hidden on wide desktop`);
        const redundantAuthor = await page.evaluate(`document.querySelectorAll('.ca-chat-by').length`);
        assert.equal(redundantAuthor, 0, `[wide ${hash}] Redundant per-reply avatar/name header (.ca-chat-by) must not appear`);

        await verifySessionUxAndFloatingViewer(page, waitUntil, consoleErrors);

        // Verify Cursor-style folder '+' quick new-chat button opens #/new scoped to agent-ws.
        const folderNewBtn = await page.evaluate(`(() => {
          const btn = document.querySelector('button[aria-label="在 agent-ws 中新建会话"]');
          if (!btn) return false;
          btn.click();
          return true;
        })()`);
        assert.equal(folderNewBtn, true, "Expected Cursor-style '+' button on agent-ws project folder");
        await waitUntil(
          page,
          'location.hash === "#/new" && !!document.querySelector(".home-composer") && document.body.innerText.includes("agent-ws")',
          "Clicking folder '+' opened #/new pre-selected to agent-ws",
          10_000,
          consoleErrors,
        );
      }
      if (hash === "#/settings/preferences") {
        const fontCheck = await page.evaluate(`(() => {
          const basePx = parseFloat(getComputedStyle(document.body).fontSize);
          const group = document.querySelector('[aria-label="字体大小"]');
          if (!group) return { ok: false, reason: "missing 字体大小 radiogroup" };
          const lgBtn = [...group.querySelectorAll('button')].find((b) => b.textContent?.trim() === '大');
          const mdBtn = [...group.querySelectorAll('button')].find((b) => b.textContent?.trim() === '标准');
          if (!lgBtn || !mdBtn) return { ok: false, reason: "missing 大/标准 buttons" };
          lgBtn.click();
          const lgDataset = document.documentElement.dataset.fontSize;
          const lgPx = parseFloat(getComputedStyle(document.body).fontSize);
          mdBtn.click();
          const mdDataset = document.documentElement.dataset.fontSize;
          return { ok: true, basePx, lgDataset, lgPx, mdDataset };
        })()`);
        assert.equal(fontCheck.ok, true, `Font size control check failed: ${JSON.stringify(fontCheck)}`);
        assert.equal(fontCheck.lgDataset, "lg");
        assert.ok(fontCheck.lgPx > fontCheck.basePx + 1, `Expected lg font size (${fontCheck.lgPx}) > base (${fontCheck.basePx})`);
        assert.equal(fontCheck.mdDataset, "md");
      }
    }

    const pageErrors = await page.evaluate("window.__REAL_HUB_PAGE_ERRORS__ || []");
    assert.deepEqual(pageErrors, [], `Unexpected uncaught page errors: ${pageErrors.join(" | ")}`);
    assert.equal(
      consoleErrors.some((msg) => msg.includes("Maximum update depth exceeded")),
      false,
      `React infinite-loop error detected: ${consoleErrors.join(" | ")}`,
    );
    assert.deepEqual(
      consoleErrors,
      [],
      `Unexpected Chrome console errors: ${consoleErrors.join(" | ")}`,
    );

    console.log(
      '[PASS] Real-Hub Test 3 — Wide 1280x800 Chrome DOM: 4 Settings pages, immutable hub_id rename, live self-rename SSE, clean session, zero console errors',
    );
  } finally {
    await page.close();
  }

  // Test 4 — Real Mobile Narrow (390x844) Chrome DOM against REAL Hub
  const mobileErrors = [];
  const phone = await launchCdpBrowser({
    width: 390,
    height: 844,
    mobile: true,
    noSandbox,
    onConsoleError: (msg) => {
      mobileErrors.push(msg);
      console.error("[real-hub mobile console.error]", msg);
    },
  });
  try {
    await phone.send("Page.addScriptToEvaluateOnNewDocument", {
      source: `(() => {
        window.__REAL_HUB_MOBILE_ERRORS__ = [];
        window.addEventListener("error", (ev) => window.__REAL_HUB_MOBILE_ERRORS__.push(ev.message));
        window.addEventListener("unhandledrejection", (ev) => window.__REAL_HUB_MOBILE_ERRORS__.push(String(ev.reason)));
      })();`,
    });
    await phone.navigate(`${uiSrv.url}/#/s/${encodeURIComponent(agent.id)}`);
    for (const [hash, readyExpr] of [
      [`#/s/${encodeURIComponent(agent.id)}`, 'document.body.innerText.includes("Real-Hub 回归对话") || document.body.innerText.includes("AlphaRenamed")'],
      ["#/settings/hosts", '!!document.querySelector(".settings-section")'],
      ["#/settings/device", 'Boolean(document.querySelector(\'[data-role="hub"]\')?.innerText?.includes("Real-Hub-Alpha"))'],
      ["#/settings/services", '!!document.querySelector(".services-page")'],
      ["#/settings/preferences", 'document.body.innerText.includes("关于")'],
    ]) {
      await phone.evaluate(`location.hash = ${JSON.stringify(hash)}`);
      await waitUntil(phone, readyExpr, `mobile 390px page ${hash} ready`, 15_000, mobileErrors);
      const check = await phone.evaluate(`({
        inner: window.innerWidth,
        doc: document.documentElement.scrollWidth,
        body: document.body.scrollWidth,
        text: document.body.innerText,
      })`);
      assert.ok(
        check.doc <= check.inner && check.body <= check.inner,
        `[mobile 390px ${hash}] horizontal overflow: doc=${check.doc}, body=${check.body}, inner=${check.inner}`,
      );
      assertNoLegacyCopy(check.text, `mobile 390px ${hash}`);
      if (hash.startsWith("#/s/")) {
        for (const bannedUi of ["自定义规则", "改动与文件", "名片"]) {
          assert.equal(check.text.includes(bannedUi), false, `[mobile 390px ${hash}] Deleted UI '${bannedUi}' must not appear`);
        }
      }
    }
    const uncaught = await phone.evaluate("window.__REAL_HUB_MOBILE_ERRORS__ || []");
    assert.deepEqual(uncaught, [], `Unexpected mobile uncaught errors: ${uncaught.join(" | ")}`);
    assert.deepEqual(mobileErrors, [], `Unexpected mobile console errors: ${mobileErrors.join(" | ")}`);
    console.log(
      "[PASS] Real-Hub Test 4 — Narrow 390x844 mobile Chrome DOM: session & all 4 Settings pages have zero overflow, zero deleted UI, zero errors",
    );
  } finally {
    await phone.close();
    await uiSrv.close();
  }
}

let activeHub = null;
let cleaningUp = false;

async function handleSignal(signal) {
  if (cleaningUp) return;
  cleaningUp = true;
  console.error(`Received ${signal}; stopping real Hub...`);
  await activeHub?.stop().catch(() => {});
  process.exit(128 + (signal === "SIGINT" ? 2 : 15));
}

process.on("SIGINT", () => void handleSignal("SIGINT"));
process.on("SIGTERM", () => void handleSignal("SIGTERM"));

const deadline = setTimeout(() => {
  console.error("Real-Hub E2E timed out after 90s");
  void activeHub?.stop().finally(() => process.exit(2));
}, 90_000);
deadline.unref();

try {
  ensureBuiltGui();
  const binPath = resolveHubBinary();
  console.log(`Real-Hub binary: ${binPath}`);
  activeHub = await startRealHub(binPath);
  console.log(`Real-Hub started: http://127.0.0.1:${activeHub.port} (pid=${activeHub.pid})`);

  const { info: initialInfo, agent } = await runTest1RealSqliteAndRoutes(activeHub);
  await runTest2LiveSseRevocation(activeHub);
  await runTest3RealChromeDom(activeHub, initialInfo, agent);
  const mismatchSrv = await startGuiProxyServer(activeHub.port, activeHub.token, { overrideApiVersion: "v999" });
  try {
    await verifyApiVersionMismatchRecovery(mismatchSrv.url, launchCdpBrowser, waitUntil, noSandbox);
  } finally {
    await mismatchSrv.close();
  }

  console.log("All 5 Real-Hub E2E tests PASS (real crossagents binary + SQLite + HTTP + SSE + Wide & Mobile Chrome + Mismatch Recovery).");
} catch (err) {
  console.error("REAL-HUB E2E FAILED:", err);
  if (activeHub) {
    console.error(activeHub.formatLogs());
  }
  process.exitCode = 1;
} finally {
  clearTimeout(deadline);
  if (activeHub) {
    await activeHub.stop();
    activeHub = null;
  }
}
