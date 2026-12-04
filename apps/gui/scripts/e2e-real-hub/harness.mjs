import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import {
  existsSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { createServer as createHttpServer, request as httpRequest } from "node:http";
import { tmpdir } from "node:os";
import { extname, join, resolve } from "node:path";
import { StringDecoder } from "node:string_decoder";
import { fileURLToPath } from "node:url";

const guiRoot = fileURLToPath(new URL("../../", import.meta.url));
const repoRoot = resolve(guiRoot, "../..");
const distDir = join(guiRoot, "dist");
const webDistDir = join(repoRoot, "apps/web/dist");
const exeName = process.platform === "win32" ? "crossagents.exe" : "crossagents";
export const noSandbox = Boolean(process.env.CA_SHOT_NO_SANDBOX || process.env.CI);
export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// Tag real browser requests before the app starts. The loopback proxy consumes this
// header locally; the Hub and the production bundle never see fixture identity.
export async function trackEventDocuments(page) {
  await page.send("Page.addScriptToEvaluateOnNewDocument", {
    source: `(() => {
      if (window !== window.top) return;
      const documentId = crypto.randomUUID();
      window.__REAL_HUB_DOCUMENT_ID__ = documentId;
      const fetch = window.fetch.bind(window);
      window.fetch = (input, init) => {
        const url = new URL(input instanceof Request ? input.url : input, location.href);
        if (url.origin !== location.origin || !["/v1/events", "/v1/agents"].includes(url.pathname)) return fetch(input, init);
        const headers = new Headers(init?.headers ?? (input instanceof Request ? input.headers : undefined));
        headers.set("x-real-hub-document-id", documentId);
        return fetch(input, { ...init, headers });
      };
    })();`,
  });
}

export async function eventDocument(page) {
  const id = await page.evaluate("window.__REAL_HUB_DOCUMENT_ID__");
  assert.ok(id, "Chrome document must have a fixture identity");
  return id;
}

export async function waitForEventWire(proxy, predicate, label) {
  const deadline = Date.now() + 10_000;
  while (Date.now() < deadline) {
    const value = predicate();
    if (value) return value;
    await sleep(40);
  }
  assert.fail(`${label}; SSE: ${JSON.stringify(proxy.eventStreams.map(({ events, ...stream }) => ({ ...stream, recent: events.slice(-5) })))}`);
}

export function activeDocumentStream(proxy, documentId) {
  const active = proxy.eventStreams.filter(stream => stream.documentId === documentId && stream.state !== "closed");
  assert.ok(active.length <= 1, `Duplicate SSE for document ${documentId}: ${JSON.stringify(active.map(({ events, ...stream }) => stream))}`);
  return active.find(stream => stream.state === "open");
}

export const TEAM_RAIL = 'aside.rail[aria-label="上下文"]';
// SessionHeader's side toggle and the narrow team ProgressStrip both open this rail.
// The adjacent ContextUsageButton is a separate dialog with its own aria-expanded.
export const TEAM_PANEL_CONTROL = [
  '.topbar button.view-toggle[aria-pressed][aria-label="上下文"]',
  '.topbar button.view-toggle[aria-pressed][aria-label="收起上下文"]',
  '.topbar .ca-chat-titles button[aria-expanded][aria-label^="上下文 · "]',
  '.topbar .ca-chat-titles button[aria-expanded][aria-label^="收起上下文 · "]',
].join(", ");

export async function openTeamRail(page, consoleErrors = []) {
  const rail = `document.querySelector(${JSON.stringify(TEAM_RAIL)})`;
  const control = `document.querySelector(${JSON.stringify(TEAM_PANEL_CONTROL)})`;
  const tools = `document.querySelector('.topbar button[aria-label="工具与浏览器"][aria-pressed]')`;
  await waitUntil(page, `!!${tools}`, "Conversation header rendered", 10_000, consoleErrors);
  // With the tools dock closed, a wide viewport may dock the rail automatically.
  await page.evaluate(`if (${tools}?.getAttribute('aria-pressed') === 'true') ${tools}.click()`);
  await waitUntil(page, `${tools}?.getAttribute('aria-pressed') === 'false' && !!(${rail} || ${control})`, "Team progress is available with tools closed", 10_000, consoleErrors);
  await page.evaluate(`if (!${rail}) ${control}?.click()`);
  await waitUntil(page, `!!${rail}`, "Team context rail opened", 10_000, consoleErrors);
}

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
  ".wasm": "application/wasm",
};

export const SAMPLE_PYTHON_SOURCE = [
  "def demo_fold(items):",
  "    total = 0",
  "    for item in items:",
  "        total += item * 2",
  "    return total",
  "",
  "class Helper:",
  "    def compute(self, x):",
  "        value = demo_fold([x, x + 1])",
  "        return value + 1",
  "",
].join("\n");

export function assertNoLegacyCopy(text, context) {
  for (const banned of ["中心", "远端执行节点", "满血", "这一轮", "收起分类", "展开分类", "主机与连接", "当前主机与设备"]) {
    assert.equal(text.includes(banned), false, `[${context}] Rendered DOM must not contain legacy copy '${banned}'`);
  }
}

function isExecutableFile(p) {
  return Boolean(p && existsSync(p) && statSync(p).isFile());
}

export function resolveHubBinary() {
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

export function ensureBuiltGui() {
  const indexHtml = join(distDir, "index.html");
  if (!existsSync(indexHtml)) {
    throw new Error(
      `Missing built GUI bundle at ${indexHtml}.\n` +
        `Build it first with:\n  npm --prefix apps/gui run build`,
    );
  }
  assert.ok(existsSync(join(webDistDir, "index.html")), "Build the Web/PWA bundle with npm --prefix apps/web run build first");
  const notices = readFileSync(join(repoRoot, "NOTICE"));
  for (const dir of [distDir, webDistDir]) {
    assert.ok(readFileSync(join(dir, "third-party-notices.txt")).equals(notices), `Third-party licenses should accompany ${dir}`);
  }
}

/** Direct loopback HTTP client to the real Hub (never uses HTTP_PROXY / keep-alive leaks). */
export function hubRequest(port, method, path, { token, body, headers = {}, timeoutMs = 10_000 } = {}) {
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

export async function startRealHub(binPath, { pluginConfig = "" } = {}) {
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
      pluginConfig,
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
 * Serves the desktop or Web bundle on loopback and forwards `/v1/*` (including live SSE)
 * to the actual Hub. The browser-based desktop harness uses its local master token.
 * Web exercises real client authentication by forwarding the browser's own Authorization header.
 */
export async function startGuiProxyServer(hubPort, hubToken, { overrideApiVersion, web = false } = {}) {
  const activeProxies = new Set();
  const eventStreams = [];
  let rosterGate;
  const frontendDir = web ? webDistDir : distDir;

  const server = createHttpServer((req, res) => {
    const rawUrl = req.url || "/";
    if (rawUrl === "/v1" || rawUrl.startsWith("/v1/") || rawUrl.startsWith("/v1?")) {
      const path = rawUrl.split("?")[0];
      const documentId = req.headers["x-real-hub-document-id"];
      const roster = req.method === "GET" && path === "/v1/agents";
      if (roster && rosterGate?.documentId === documentId) rosterGate?.requests.add(req);
      const headers = web ? {} : { authorization: `Bearer ${hubToken}` };
      if (web && typeof req.headers.authorization === "string") headers.authorization = req.headers.authorization;
      for (const name of ["content-type", "accept", "last-event-id", "x-crossagents-client-os"]) {
        const value = req.headers[name];
        if (typeof value === "string") headers[name] = value;
      }

      const stream = path === "/v1/events" ? {
        id: eventStreams.length + 1, documentId, referer: req.headers.referer,
        url: rawUrl, lastEventId: headers["last-event-id"], state: "pending", events: [],
      } : undefined;
      if (stream) eventStreams.push(stream);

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
          if (res.destroyed) {
            upstreamRes.destroy();
            return;
          }
          const outHeaders = {
            "content-type": upstreamRes.headers["content-type"] || "application/octet-stream",
            "cache-control": "no-cache",
          };
          if (overrideApiVersion && req.method === "GET" && path === "/v1/info") {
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
          if (roster && rosterGate && documentId === rosterGate.documentId) {
            const gate = rosterGate;
            gate.requests.add(req);
            const chunks = [];
            upstreamRes.on("data", chunk => chunks.push(chunk));
            upstreamRes.on("end", () => {
              const body = Buffer.concat(chunks);
              gate.responses.push({ status: upstreamRes.statusCode, body: body.toString("utf8") });
              void gate.released.then(() => {
                if (res.destroyed) return;
                res.writeHead(upstreamRes.statusCode ?? 502, outHeaders);
                res.end(body);
              });
            });
            upstreamRes.on("error", () => res.destroy());
            return;
          }
          res.writeHead(upstreamRes.statusCode ?? 502, outHeaders);
          res.flushHeaders();
          if (stream && upstreamRes.statusCode === 200 && outHeaders["content-type"].startsWith("text/event-stream")) {
            stream.state = "open";
            const decoder = new StringDecoder("utf8");
            let buffer = "";
            upstreamRes.on("data", chunk => {
              buffer += decoder.write(chunk).replace(/\r/g, "");
              let end;
              while ((end = buffer.indexOf("\n\n")) >= 0) {
                const block = buffer.slice(0, end);
                buffer = buffer.slice(end + 2);
                const data = block.split("\n").filter(line => line.startsWith("data: ")).map(line => line.slice(6)).join("\n");
                if (data) {
                  const { seq, type, ts, data: payload } = JSON.parse(data);
                  stream.events.push({ seq, type, ts, agent: payload?.id, message: payload?.message_id });
                }
              }
            });
          }
          upstreamRes.pipe(res);
          upstreamRes.on("error", () => res.destroy());
        },
      );

      const entry = { stream, res, upstreamReq };
      activeProxies.add(entry);
      const cleanup = () => activeProxies.delete(entry);
      res.on("close", () => {
        if (stream) stream.state = "closed";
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
    const filePath = resolve(frontendDir, rel);
    if (!filePath.startsWith(frontendDir) || !existsSync(filePath) || !statSync(filePath).isFile()) {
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
    eventStreams,
    holdAgentRoster(documentId) {
      assert.ok(documentId, "Roster gate must target a browser document");
      assert.ok(!rosterGate, "Only one roster gate may be active");
      let release;
      const gate = rosterGate = {
        documentId, requests: new Set(), responses: [],
        released: new Promise(resolve => { release = resolve; }),
      };
      return {
        get calls() { return gate.requests.size; },
        responses: gate.responses,
        release() {
          rosterGate = undefined;
          release();
        },
      };
    },
    disconnectEventStream(stream) {
      const entry = [...activeProxies].find(entry => entry.stream === stream);
      assert.ok(entry && stream.state === "open", `SSE #${stream.id} must still be connected`);
      entry.res.destroy();
      entry.upstreamReq.destroy();
    },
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

export async function waitUntil(page, expr, label, timeoutMs = 15_000, consoleErrors = []) {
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
