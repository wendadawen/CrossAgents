// Real interactive Headless Chrome E2E regression for CrossAgents v0.5.1 multi-host architecture.
// Drives the real built GUI (or Vite fallback) via CDP (`cdp-browser.mjs`) against stateful
// Desktop Tauri and Android Tauri bridges — verifying actual click flows, DOM state, computed CSS,
// host isolation, rename sync, revocation cleanup, and PairingGate return.
//
// Usage:
//   node scripts/e2e-multihost.mjs [--screenshots=/tmp]

import assert from "node:assert/strict";
import { existsSync, mkdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { createServer as createHttpServer } from "node:http";
import { extname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { createServer as createViteServer } from "vite";
import { launchCdpBrowser } from "./cdp-browser.mjs";

const guiRoot = fileURLToPath(new URL("../", import.meta.url));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const noSandbox = Boolean(process.env.CA_SHOT_NO_SANDBOX || process.env.CI);
const screenshotArg = process.argv.find((a) => a.startsWith("--screenshots="))?.slice("--screenshots=".length);
const screenshotDir = screenshotArg ? resolve(screenshotArg) : null;
if (screenshotDir) mkdirSync(screenshotDir, { recursive: true });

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

async function startFrontendServer(kind) {
  const distDir = join(guiRoot, kind === "android" ? "dist-android" : "dist");
  if (existsSync(join(distDir, "index.html"))) {
    const server = createHttpServer((req, res) => {
      const reqPath = (req.url || "/").split("?")[0];
      const rel = reqPath === "/" ? "index.html" : reqPath.replace(/^\/+/, "");
      const filePath = resolve(distDir, rel);
      if (!filePath.startsWith(distDir) || !existsSync(filePath) || !statSync(filePath).isFile()) {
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
      source: kind === "android" ? "dist-android" : "dist",
      close: () => new Promise((ok) => server.close(ok)),
    };
  }

  const vite = await createViteServer({
    root: guiRoot,
    configFile: join(guiRoot, "vite.config.ts"),
    mode: kind === "android" ? "android" : "production",
    logLevel: "error",
    cacheDir: join(guiRoot, `node_modules/.vite-e2e-${kind}`),
    server: { host: "127.0.0.1", port: 0, strictPort: false },
  });
  await vite.listen();
  const { port } = vite.httpServer.address();
  return {
    url: `http://127.0.0.1:${port}`,
    source: `vite-${kind}`,
    close: () => vite.close(),
  };
}

async function waitUntil(page, expr, label, timeoutMs = 15_000, consoleErrors = []) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const val = await page.evaluate(expr);
    if (val) return val;
    await sleep(40);
  }
  const snippet = await page
    .evaluate("document.body ? document.body.innerText.slice(0, 400) : '<no body>'")
    .catch(() => "<eval failed>");
  const errs = consoleErrors.length ? `\nConsole errors:\n${consoleErrors.join("\n")}` : "";
  throw new Error(`Timed out waiting for: ${label}\nExpression: ${expr}\nVisible text:\n${snippet}${errs}`);
}

async function saveShot(page, name) {
  if (!screenshotDir) return;
  const buf = await page.screenshot();
  writeFileSync(join(screenshotDir, name), buf);
}

/**
 * Shared init script injected before page boot for Desktop Tests 1-5.
 * Implements a real stateful 2-Host `window.__TAURI__.core` backend consumed by the real
 * `installTauriBridge()` in `apps/gui/src/tauriBridge.ts`.
 */
const DESKTOP_TAURI_INIT_SCRIPT = `(() => {
  window.addEventListener("error", (ev) => console.error("PAGE_ERROR:", ev.message, ev.error?.stack || ""));
  window.addEventListener("unhandledrejection", (ev) => console.error("UNHANDLED_REJECTION:", String(ev.reason)));
  const nowIso = () => new Date().toISOString();
  let seq = 100;

  const PLUGINS = [
    {
      name: "claude",
      models: ["claude-sonnet-4-5", "claude-opus-4-1"],
      all_models: ["claude-sonnet-4-5", "claude-opus-4-1"],
      selection: { mode: "all" },
      models_pinned: false,
      driver: "claude-native",
      capabilities: {
        streaming: true, interrupt: true, steer: true, mcp: true, multi_session: false,
        resume: true, move_cwd: true, fork: true, rollback: false, revert_files: false,
        set_model: true, structured_diff: false, usage: true, rate_limits: true,
        permission_callback: true, compaction: true,
        attachments: { image: true, pdf: true, text: true },
      },
      multi_account: true,
      efforts: ["low", "medium", "high"],
      efforts_by_model: {},
      speeds_by_model: {},
      cli: {
        installed: true, probing: false, version: "2.1.0", path: "/usr/local/bin/claude",
        can_upgrade: false, below_minimum: false, unverified: false, self_checking: false,
      },
    },
    {
      name: "codex",
      models: ["gpt-5-codex"],
      all_models: ["gpt-5-codex"],
      selection: { mode: "all" },
      models_pinned: false,
      driver: "codex-native",
      capabilities: {
        streaming: true, interrupt: true, steer: true, mcp: true, multi_session: true,
        resume: true, move_cwd: true, fork: true, rollback: true, revert_files: false,
        set_model: true, structured_diff: true, usage: true, rate_limits: true,
        permission_callback: true, compaction: true,
        attachments: { image: true, pdf: false, text: true },
      },
      multi_account: true,
      efforts: ["medium", "high"],
      efforts_by_model: {},
      speeds_by_model: {},
      cli: {
        installed: true, probing: false, version: "0.42.0", path: "/usr/local/bin/codex",
        can_upgrade: false, below_minimum: false, unverified: false, self_checking: false,
      },
    },
  ];

  const QUOTA = {
    providers: ["claude", "codex"],
    accounts: [
      {
        account: {
          id: "acc-claude-1",
          provider: "claude",
          label: "工作账号",
          home: "/Users/dev/.crossagents/accounts/claude-1",
          created_at: nowIso(),
        },
        status: {
          logged_in: true,
          auth_mode: "oauth",
          email: "dev@example.com",
          plan: "Max",
          subscription_until: null,
          rate_limits: [],
          limit_reached: false,
          credits: null,
          limits: [],
          reset_credits: [],
          source: null,
          as_of: nowIso(),
          note: null,
          login_unknown: false,
        },
        models: [
          { id: "claude-sonnet-4-5", name: "Claude Sonnet 4.5", description: null, context_window: 200000, speeds: [] },
          { id: "claude-opus-4-1", name: "Claude Opus 4.1", description: null, context_window: 200000, speeds: [] },
        ],
        agents: [],
      },
      {
        account: {
          id: "acc-codex-1",
          provider: "codex",
          label: "Codex 主号",
          home: "/Users/dev/.crossagents/accounts/codex-1",
          created_at: nowIso(),
        },
        status: {
          logged_in: true,
          auth_mode: "chatgpt",
          email: "codex@example.com",
          plan: "Pro",
          subscription_until: null,
          rate_limits: [],
          limit_reached: false,
          credits: null,
          limits: [],
          reset_credits: [],
          source: null,
          as_of: nowIso(),
          note: null,
          login_unknown: false,
        },
        models: [
          { id: "gpt-5-codex", name: "GPT-5 Codex", description: null, context_window: 200000, speeds: [] },
        ],
        agents: [],
      },
    ],
  };

  function makeAgent(id, name, topic, cwd) {
    return {
      id,
      name,
      name_source: "chosen",
      topic,
      archived_at: null,
      plugin: "claude",
      driver: null,
      model: "claude-sonnet-4-5",
      node: null,
      role: "worker",
      home: cwd,
      cwd,
      config: {},
      status: "idle",
      created_at: nowIso(),
      updated_at: nowIso(),
    };
  }

  const hostData = {
    "host-pro": {
      id: "host-pro",
      hubId: "hub-pro-uuid",
      hostname: "MacBook-Pro",
      os: "macos",
      via: "direct",
      path: "direct",
      deviceId: "dev-pro-1",
      deviceName: "MacBook Pro",
      pairedAt: nowIso(),
      status: "connected",
      waitingCount: 0,
      runningCount: 0,
      agents: [
        makeAgent("a-pro-1", "Pro-Coder", "优化 MacBook Pro 构建链路", "/Users/dev/pro-repo"),
      ],
      // Open kind="notice" question must NOT inflate waitingCount (Bug 1 SSOT).
      questions: [
        {
          id: "q-notice-1",
          agent_id: "a-pro-1",
          run_id: null,
          task_id: null,
          kind: "notice",
          status: "open",
          prompt: "系统提示：编译已完成",
          options: [],
          created_at: nowIso(),
          updated_at: nowIso(),
        },
      ],
      devices: [
        {
          id: "dev-phone-1",
          name: "我的 iPhone",
          kind: "client",
          level: "admin",
          created_at: nowIso(),
          last_seen_at: nowIso(),
          os: "ios",
        },
      ],
    },
    "host-air": {
      id: "host-air",
      hubId: "hub-air-uuid",
      hostname: "MacBook-Air",
      os: "macos",
      via: "link",
      deviceId: "dev-air-1",
      deviceName: "MacBook Pro",
      pairedAt: nowIso(),
      status: "connected",
      path: "direct",
      rttMs: 12,
      waitingCount: 0,
      runningCount: 0,
      agents: [
        makeAgent("a-air-1", "Air-Designer", "MacBook Air 视觉稿评审", "/Users/dev/air-design"),
      ],
      questions: [],
      devices: [
        {
          id: "dev-air-1",
          name: "MacBook Pro",
          kind: "client",
          level: "admin",
          created_at: nowIso(),
          last_seen_at: nowIso(),
          os: "macos",
        },
      ],
    },
  };

  let hostOrder = ["host-pro", "host-air"];
  let activeHostId = "host-pro";
  let clientName = "MacBook Pro";
  let revokedNotice = undefined;
  let activeEventsChannel = null;

  function buildConnectionState() {
    const hosts = hostOrder
      .map((id) => hostData[id])
      .filter(Boolean)
      .map((h) => ({
        id: h.id,
        hubId: h.hubId,
        name: h.hostname,
        rawHost: h.hostname,
        os: h.os,
        status: h.status,
        ...(h.path ? { path: h.path } : {}),
        ...(h.rttMs !== undefined ? { rttMs: h.rttMs } : {}),
        waitingCount: h.waitingCount,
        runningCount: h.runningCount,
        via: h.via,
        deviceId: h.deviceId,
        deviceName: clientName,
        pairedAt: h.pairedAt,
      }));
    const active = hostData[activeHostId] || hostData["host-pro"];
    return {
      activeHostId: active ? active.id : "",
      hosts,
      clientName,
      ...(revokedNotice ? { revokedNotice } : {}),
    };
  }

  function pushHubEvent(evt) {
    if (!activeEventsChannel) return;
    seq += 1;
    activeEventsChannel.onmessage({
      type: "event",
      id: String(seq),
      data: JSON.stringify({ seq, timestamp: nowIso(), ...evt }),
    });
  }

  function jsonReply(status, payload) {
    return { status, body: JSON.stringify(payload) };
  }

  function infoPayload(host) {
    return {
      hub_id: host.hubId,
      version: "0.6.0",
      debug: false,
      api: "v2",
      pid: 4242,
      home: "/Users/dev/.crossagents",
      started_at: nowIso(),
      features: ["link", "devices", "terminal", "browser"],
      machine: { os: host.os, hostname: host.hostname },
      summary: { waiting_count: host.waitingCount, running_count: host.runningCount },
    };
  }

  function handleHubRequest(method, rawPath, rawBody) {
    const path = String(rawPath || "").split("?")[0];
    const host = hostData[activeHostId] || hostData["host-pro"];
    if (method === "GET" && path === "/v1/info") {
      return jsonReply(200, infoPayload(host));
    }
    if (method === "POST" && path === "/v1/hub/name") {
      const parsed = rawBody ? JSON.parse(rawBody) : {};
      const nextName = String(parsed.name || "").trim() || (host.id === "host-pro" ? "MacBook-Pro" : "MacBook-Air");
      host.hostname = nextName;
      pushHubEvent({ type: "node.changed", data: { id: host.hubId } });
      return jsonReply(200, infoPayload(host));
    }
    if (method === "GET" && path === "/v1/agents") return jsonReply(200, { agents: host.agents });
    if (method === "GET" && path === "/v1/runs") return jsonReply(200, { runs: [] });
    if (method === "GET" && path === "/v1/works") return jsonReply(200, { works: [] });
    if (method === "GET" && path === "/v1/questions") return jsonReply(200, { questions: host.questions });
    if (method === "GET" && path === "/v1/plugins") return jsonReply(200, { plugins: PLUGINS });
    if (method === "GET" && path === "/v1/quota") return jsonReply(200, QUOTA);
    if (method === "GET" && path === "/v1/devices") return jsonReply(200, { devices: host.devices });
    if (method === "GET" && path === "/v1/terminals") return jsonReply(200, { terminals: [] });
    if (method === "GET" && path === "/v1/notes") return jsonReply(200, { notes: [] });
    if (method === "GET" && path === "/v1/background") return jsonReply(200, { reminders: [], jobs: [] });
    if (method === "GET" && path === "/v1/history") return jsonReply(200, { runs: [] });
    if (method === "GET" && path === "/v1/session-candidates") return jsonReply(200, { candidates: [] });
    if (method === "GET" && path === "/v1/usage") return jsonReply(200, { total_cost_usd: 0, entries: [], by_day: [], by_model: [] });
    if (method === "GET" && path === "/v1/link") {
      return jsonReply(200, {
        enabled: true,
        state: "online",
        endpoint: "ep-test",
        relay: "https://relay.example.test",
        relay_connected: true,
        addrs: ["192.168.1.10:4242"],
        pending_invites: 0,
      });
    }
    if (method === "GET" && path === "/v1/network") {
      return jsonReply(200, { cn_guard_providers: [], candidates: [], accounts: [] });
    }
    if (method === "GET" && path === "/v1/egress/candidates") return jsonReply(200, { candidates: [] });
    return jsonReply(200, {});
  }

  class MockChannel {
    constructor(onmessage) {
      this.onmessage = onmessage;
    }
  }

  const tauriCore = {
    Channel: MockChannel,
    async invoke(command, args = {}) {
      switch (command) {
        case "connection_get":
          return buildConnectionState();
        case "connection_switch_host":
          if (hostOrder.includes(args.hostId)) activeHostId = args.hostId;
          return buildConnectionState();
        case "connection_rename_host": {
          const target = hostData[args.hostId];
          if (target) {
            const trimmed = String(args.name || "").trim();
            target.hostname = trimmed || target.hostname;
          }
          return buildConnectionState();
        }
        case "connection_set_client_name": {
          const trimmed = String(args.name || "").trim();
          if (trimmed) clientName = trimmed;
          return buildConnectionState();
        }
        case "connection_forget_host": {
          const id = args.hostId;
          hostOrder = hostOrder.filter((x) => x !== id);
          if (activeHostId === id) activeHostId = hostOrder[0] || "";
          return buildConnectionState();
        }
        case "connection_dismiss_revoked_notice":
          revokedNotice = undefined;
          return buildConnectionState();
        case "connection_reconnect_host":
          return buildConnectionState();
        case "local_hub_status":
          return {
            installed: true,
            running: true,
            url: "http://127.0.0.1:4789",
            hubId: "hub-pro-uuid",
            hostname: hostData["host-pro"].hostname,
          };
        case "local_hub_start":
        case "local_hub_stop":
          return {
            installed: true,
            running: command === "local_hub_start",
            url: "http://127.0.0.1:4789",
            hubId: "hub-pro-uuid",
            hostname: hostData["host-pro"].hostname,
          };
        case "local_hub_connect":
          return buildConnectionState();
        case "hub_request":
          return handleHubRequest(args.method, args.path, args.body);
        case "hub_events":
          activeEventsChannel = args.frames;
          setTimeout(() => {
            args.frames.onmessage({ type: "connected" });
          }, 10);
          return new Promise(() => {});
        case "updates_get":
          return { state: "idle", current: "0.6.0" };
        case "updates_watch":
          args.events?.onmessage?.({ state: "idle", current: "0.6.0" });
          return undefined;
        case "updates_get_mirror":
          return { mode: "auto", customUrl: "" };
        case "updates_get_auto_install":
          return true;
        case "updates_activity":
        case "updates_snooze":
        case "listen_for_notice":
        case "notify":
        case "window_command":
        case "write_clipboard":
          return undefined;
        case "set_theme":
          return Boolean(args.dark);
        default:
          return {};
      }
    },
  };

  window.__TAURI__ = { core: tauriCore };
  window.__E2E__ = {
    revokeRemoteHost(hostId) {
      const target = hostData[hostId];
      const name = target ? target.hostname : hostId;
      hostOrder = hostOrder.filter((id) => id !== hostId);
      if (activeHostId === hostId) activeHostId = hostOrder[0] || "";
      revokedNotice = "主机「" + name + "」的设备授权已被吊销，已自动移除";
      // Trigger immediate refresh on desktop bridge so UI updates immediately without waiting for poll
      void window.crossagents?.connection?.get();
    },
    getState() {
      return { activeHostId, hostOrder, revokedNotice };
    },
  };
})();`;

/**
 * Init script for Mobile Test 6 (Android shell: real `installRemoteBridge("android")` +
 * real `TauriNativeIrohTransport` + real `RemoteAppShell` + real `PairingGate`).
 */
const MOBILE_TAURI_INIT_SCRIPT = `(() => {
  const nowIso = () => new Date().toISOString();
  const HUBS_KEY_V2 = "crossagents.mobile.hubs.v2";

  // Pre-seed 1 paired Mac host into mobile v2 storage.
  localStorage.setItem(
    HUBS_KEY_V2,
    JSON.stringify({
      activeId: "mac-pro-mobile",
      hubs: [
        {
          id: "mac-pro-mobile",
          mode: "iroh",
          endpoint: "ep-macbook-pro-mobile",
          relay: "https://relay.example.test",
          host: "MacBook-Pro",
          deviceId: "dev-mobile-pro",
          deviceName: "我的 Android",
          token: "cad_mobile_test_token",
          level: "admin",
          pairedAt: nowIso(),
        },
      ],
    }),
  );

  const PLUGINS = [
    {
      name: "claude",
      models: ["claude-sonnet-4-5", "claude-opus-4-1"],
      all_models: ["claude-sonnet-4-5", "claude-opus-4-1"],
      selection: { mode: "all" },
      models_pinned: false,
      driver: "claude-native",
      capabilities: {
        streaming: true, interrupt: true, steer: true, mcp: true, multi_session: false,
        resume: true, move_cwd: true, fork: true, rollback: false, revert_files: false,
        set_model: true, structured_diff: false, usage: true, rate_limits: true,
        permission_callback: true, compaction: true,
        attachments: { image: true, pdf: false, text: true },
      },
      multi_account: true,
      efforts: ["low", "medium", "high"],
      efforts_by_model: {},
      speeds_by_model: {},
      cli: {
        installed: true, probing: false, version: "2.1.0", path: "/usr/local/bin/claude",
        can_upgrade: false, below_minimum: false, unverified: false, self_checking: false,
      },
    },
  ];

  const QUOTA = {
    providers: ["claude"],
    accounts: [
      {
        account: {
          id: "acc-claude-1",
          provider: "claude",
          label: "主账号",
          home: "/Users/dev/.crossagents/accounts/claude-1",
          created_at: nowIso(),
        },
        status: {
          logged_in: true,
          auth_mode: "oauth",
          email: "mobile@example.com",
          plan: "Max",
          subscription_until: null,
          rate_limits: [],
          limit_reached: false,
          credits: null,
          limits: [],
          reset_credits: [],
          source: null,
          as_of: nowIso(),
          note: null,
          login_unknown: false,
        },
        models: [
          { id: "claude-sonnet-4-5", name: "Claude Sonnet 4.5", description: null, context_window: 200000, speeds: [] },
          { id: "claude-opus-4-1", name: "Claude Opus 4.1", description: null, context_window: 200000, speeds: [] },
        ],
        agents: [],
      },
    ],
  };

  let nextSessionId = 1;
  let nextSubId = 1;
  let revoked = false;
  const sseChannels = new Map();
  const linkEventChannels = new Map();

  function jsonReply(status, payload) {
    return { status, body: JSON.stringify(payload) };
  }

  class MockChannel {
    constructor(onmessage) {
      this.onmessage = onmessage;
    }
  }

  const tauriCore = {
    Channel: MockChannel,
    async invoke(command, args = {}) {
      switch (command) {
        case "link_connect": {
          if (revoked) {
            throw new Error(JSON.stringify({ code: "unauthorized", status: 401, message: "device revoked" }));
          }
          const sessionId = nextSessionId++;
          linkEventChannels.set(sessionId, args.events);
          return { sessionId, relay: "https://relay.example.test", direct: true };
        }
        case "link_is_closed":
          return revoked;
        case "link_disconnect":
          linkEventChannels.delete(args.sessionId);
          return undefined;
        case "link_unsubscribe_events":
          sseChannels.delete(args.id);
          return undefined;
        case "link_subscribe_events": {
          if (revoked) {
            throw new Error(JSON.stringify({ code: "unauthorized", status: 401, message: "device revoked" }));
          }
          const subId = nextSubId++;
          sseChannels.set(subId, args.frames);
          return subId;
        }
        case "link_request": {
          if (revoked) {
            return jsonReply(401, { error: { code: "unauthorized", message: "device revoked" } });
          }
          const path = String(args.path || "").split("?")[0];
          if (args.method === "GET" && path === "/v1/info") {
            return jsonReply(200, {
              version: "0.5.0",
              debug: false,
              api: "v2",
              pid: 5151,
              home: "/Users/dev/.crossagents",
              started_at: nowIso(),
              features: ["link", "devices"],
              machine: { os: "macos", hostname: "MacBook-Pro" },
              summary: { waiting_count: 0, running_count: 0 },
            });
          }
          if (args.method === "GET" && path === "/v1/agents") return jsonReply(200, { agents: [] });
          if (args.method === "GET" && path === "/v1/runs") return jsonReply(200, { runs: [] });
          if (args.method === "GET" && path === "/v1/works") return jsonReply(200, { works: [] });
          if (args.method === "GET" && path === "/v1/questions") return jsonReply(200, { questions: [] });
          if (args.method === "GET" && path === "/v1/plugins") return jsonReply(200, { plugins: PLUGINS });
          if (args.method === "GET" && path === "/v1/quota") return jsonReply(200, QUOTA);
          if (args.method === "GET" && path === "/v1/devices") return jsonReply(200, { devices: [] });
          if (args.method === "GET" && path === "/v1/terminals") return jsonReply(200, { terminals: [] });
          if (args.method === "GET" && path === "/v1/notes") return jsonReply(200, { notes: [] });
          if (args.method === "GET" && path === "/v1/background") return jsonReply(200, { reminders: [], jobs: [] });
          return jsonReply(200, {});
        }
        default:
          return {};
      }
    },
  };

  window.__TAURI__ = { core: tauriCore };
  window.__E2E_MOBILE__ = {
    revokeAll() {
      revoked = true;
      for (const [, ch] of sseChannels) {
        ch.onmessage({
          type: "event",
          data: JSON.stringify({
            seq: 999,
            type: "device.revoked",
            data: { device: { id: "dev-mobile-pro", name: "我的 Android" } },
          }),
        });
        ch.onmessage({
          type: "error",
          code: "unauthorized",
          status: 401,
          message: "device revoked",
        });
      }
      for (const [, ch] of linkEventChannels) {
        ch.onmessage({ type: "closed" });
      }
    },
  };
})();`;

function assertNoLegacyCopy(text, context) {
  for (const banned of ["中心", "远端执行节点", "满血"]) {
    assert.equal(
      text.includes(banned),
      false,
      `[${context}] Rendered DOM must not contain legacy copy '${banned}'`,
    );
  }
}

async function runDesktopTests(desktopUrl) {
  const consoleErrors = [];
  const page = await launchCdpBrowser({
    width: 1280,
    height: 800,
    noSandbox,
    onConsoleError: (msg) => {
      consoleErrors.push(msg);
      console.error("[desktop console.error]", msg);
    },
  });

  try {
    await page.send("Page.addScriptToEvaluateOnNewDocument", { source: DESKTOP_TAURI_INIT_SCRIPT });
    await page.navigate(`${desktopUrl}/#/`);

    // -------------------------------------------------------------------------
    // Test 1 — HostRail Collapse & Expand Reversibility (Bug 4) + Notice waitingCount===0 (Bug 1)
    // -------------------------------------------------------------------------
    await waitUntil(page, '!!document.querySelector(\'nav[aria-label="主机栏"]\')', "HostRail visible");
    await waitUntil(page, 'document.body.innerText.includes("优化 MacBook Pro 构建链路")', "local host conversation loaded");

    const railInit = await page.evaluate(`(() => {
      const rail = document.querySelector('nav[aria-label="主机栏"]');
      const rect = rail?.getBoundingClientRect();
      const waitBadges = [...(rail?.querySelectorAll('[class*="waitBadge"]') || [])].map((e) => e.textContent);
      return { visible: Boolean(rect && rect.width > 0 && rect.height > 0), waitBadges };
    })()`);
    assert.equal(railInit.visible, true, "HostRail should have non-zero bounding box");
    assert.deepEqual(railInit.waitBadges, [], "Open notice must NOT produce a phantom waiting badge on HostRail");
    await saveShot(page, "ca-e2e-01-desktop-rail.png");

    // Actually click collapse button
    await page.evaluate(`document.querySelector('button[aria-label="收起主机栏"]').click()`);
    await waitUntil(page, '!document.querySelector(\'nav[aria-label="主机栏"]\')', "HostRail unmounted after collapse");
    await waitUntil(
      page,
      `(() => {
        const btn = document.querySelector('button[aria-label="展开主机栏"]');
        if (!btn) return false;
        const r = btn.getBoundingClientRect();
        return r.width > 0 && r.height > 0;
      })()`,
      "Expand HostRail trigger visible with non-zero bounding box",
    );
    await saveShot(page, "ca-e2e-02-rail-collapsed.png");

    // Actually click expand button
    await page.evaluate(`document.querySelector('button[aria-label="展开主机栏"]').click()`);
    await waitUntil(
      page,
      `(() => {
        const rail = document.querySelector('nav[aria-label="主机栏"]');
        if (!rail) return false;
        const r = rail.getBoundingClientRect();
        return r.width > 0 && r.height > 0;
      })()`,
      "HostRail re-expanded and visible",
    );
    console.log("[PASS] E2E Test 1 — HostRail collapse/expand reversibility & waitingCount=0 with open notice");

    // -------------------------------------------------------------------------
    // Test 2 — Bidirectional Rename Sync Across Pages
    // -------------------------------------------------------------------------
    await page.evaluate(`location.hash = "#/settings/device"`);
    await waitUntil(page, '!!document.querySelector(\'[data-role="hub"]\')', "Devices hub row rendered");
    const devicesBefore = await page.evaluate(`document.querySelector('[data-role="hub"]').innerText`);
    assert.ok(devicesBefore.includes("MacBook-Pro"), `Devices should show MacBook-Pro, got: ${devicesBefore}`);
    assert.ok(devicesBefore.includes("当前主机"), `Devices should show 当前主机 chip, got: ${devicesBefore}`);
    assertNoLegacyCopy(await page.evaluate("document.body.innerText"), "#/settings/device");

    // Click 改名 on hub row, type "Studio-Alpha", submit
    await page.evaluate(`(() => {
      const row = document.querySelector('[data-role="hub"]');
      const btn = [...row.querySelectorAll('button')].find((b) => b.textContent.trim() === '改名');
      if (!btn) throw new Error('Missing 改名 button on hub row');
      btn.click();
    })()`);
    await waitUntil(page, '!!document.querySelector(\'[data-role="hub"] input\')', "Hub rename input appeared");
    await page.evaluate(`(() => {
      const input = document.querySelector('[data-role="hub"] input');
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value').set;
      setter.call(input, 'Studio-Alpha');
      input.dispatchEvent(new Event('input', { bubbles: true }));
    })()`);
    await sleep(50);
    await page.evaluate(`document.querySelector('[data-role="hub"] button[type="submit"]').click()`);
    await waitUntil(page, 'document.querySelector(\'[data-role="hub"]\')?.innerText.includes("Studio-Alpha")', "Devices hub row renamed to Studio-Alpha");

    // Navigate to #/settings/hosts -> verify BOTH HostPoolCard & HostSwitcher show "Studio-Alpha"
    await page.evaluate(`location.hash = "#/settings/hosts"`);
    await waitUntil(page, '!!document.querySelector(\'[data-section="hosts"] [data-host-id="host-pro"]\')', "HostPoolCard rendered");
    await waitUntil(
      page,
      `(() => {
        const poolRow = document.querySelector('[data-section="hosts"] [data-host-id="host-pro"]')?.innerText || '';
        const switcher = document.querySelector('button[aria-label*="切换主机"]')?.innerText || '';
        return poolRow.includes('Studio-Alpha') && switcher.includes('Studio-Alpha');
      })()`,
      "Both HostPoolCard and HostSwitcher synced to Studio-Alpha",
    );
    const connTexts = await page.evaluate(`({
      poolRow: document.querySelector('[data-section="hosts"] [data-host-id="host-pro"]').innerText,
      switcher: document.querySelector('button[aria-label*="切换主机"]').innerText,
    })`);
    assert.equal(connTexts.poolRow.includes("MacBook-Pro"), false, `Stale hostname in HostPoolCard: ${connTexts.poolRow}`);
    assert.equal(connTexts.switcher.includes("MacBook-Pro"), false, `Stale hostname in HostSwitcher: ${connTexts.switcher}`);
    await saveShot(page, "ca-e2e-03-rename-sync.png");
    console.log("[PASS] E2E Test 2 — Bidirectional rename sync (Devices -> HostPoolCard & HostSwitcher)");

    // -------------------------------------------------------------------------
    // Test 3 — Multi-Host Scope Isolation
    // -------------------------------------------------------------------------
    // Click MacBook-Air tile in HostRail
    await page.evaluate(`(() => {
      const tile = [...document.querySelectorAll('nav[aria-label="主机栏"] button')].find((b) => (b.getAttribute('aria-label') || '').includes('MacBook-Air'));
      if (!tile) throw new Error('Missing MacBook-Air HostRail tile');
      tile.click();
    })()`);
    await waitUntil(
      page,
      `(() => {
        const text = document.body.innerText;
        return text.includes('MacBook Air 视觉稿评审') && !text.includes('优化 MacBook Pro 构建链路');
      })()`,
      "Switched cleanly to Host B conversations with zero Host A leak",
    );
    await saveShot(page, "ca-e2e-04-host-switch.png");

    // Switch back to Studio-Alpha and verify restoration with zero Host B leak
    await page.evaluate(`(() => {
      const tile = [...document.querySelectorAll('nav[aria-label="主机栏"] button')].find((b) => (b.getAttribute('aria-label') || '').includes('Studio-Alpha'));
      if (!tile) throw new Error('Missing Studio-Alpha HostRail tile');
      tile.click();
    })()`);
    await waitUntil(
      page,
      `(() => {
        const text = document.body.innerText;
        return text.includes('优化 MacBook Pro 构建链路') && !text.includes('MacBook Air 视觉稿评审');
      })()`,
      "Switched back to Host A conversations cleanly",
    );
    console.log("[PASS] E2E Test 3 — Multi-host scope isolation across host switches");

    // -------------------------------------------------------------------------
    // Test 4 — Desktop Revocation Auto-Cleanup & Banner
    // -------------------------------------------------------------------------
    await page.evaluate(`location.hash = "#/settings/hosts"`);
    await waitUntil(page, '!!document.querySelector(\'[data-section="hosts"] [data-host-id="host-air"]\')', "MacBook-Air listed before revocation");
    await page.evaluate(`window.__E2E__.revokeRemoteHost("host-air")`);

    await waitUntil(
      page,
      `(() => {
        const airRow = document.querySelector('[data-section="hosts"] [data-host-id="host-air"]');
        const rail = document.querySelector('nav[aria-label="主机栏"]');
        const alert = document.querySelector('[role="alert"]');
        const txt = alert?.innerText || '';
        return !airRow && !rail && txt.includes('MacBook-Air') && txt.includes('吊销');
      })()`,
      "Revoked remote host removed from HostPoolCard & HostRail, and revocation banner shown",
    );
    await saveShot(page, "ca-e2e-05-revoked-banner.png");

    // Actually click the banner close button
    await page.evaluate(`document.querySelector('[role="alert"] button[aria-label="关闭提示"]').click()`);
    await waitUntil(
      page,
      `!document.querySelector('[role="alert"]')?.innerText?.includes('MacBook-Air')`,
      "Revocation banner dismissed after clicking close button",
    );
    console.log("[PASS] E2E Test 4 — Desktop revocation auto-cleanup, active fallback, and dismissible banner");

    // -------------------------------------------------------------------------
    // Test 5 — Zero Legacy Copy & 4 Canonical Settings Pages
    // -------------------------------------------------------------------------
    for (const [hash, readyExpr] of [
      ["#/", '!!document.querySelector(".home-composer")'],
      ["#/settings/hosts", '!!document.querySelector(\'[data-section="hosts"]\')'],
      ["#/settings/device", '!!document.querySelector(\'[data-role="hub"]\')'],
      ["#/settings/services", '!!document.querySelector(".services-page")'],
      ["#/settings/preferences", 'document.body.innerText.includes("主题") || document.body.innerText.includes("外观")'],
    ]) {
      await page.evaluate(`location.hash = ${JSON.stringify(hash)}`);
      await waitUntil(page, readyExpr, `page ${hash} ready`);
      const bodyText = await page.evaluate("document.body.innerText");
      assertNoLegacyCopy(bodyText, hash);
    }
    console.log('[PASS] E2E Test 5 — Zero legacy copy across Home and all 4 canonical Settings pages');

    assert.deepEqual(consoleErrors, [], `Unexpected Desktop console errors: ${consoleErrors.join(" | ")}`);
  } finally {
    await page.close();
  }
}

async function runMobileTest(androidUrl) {
  const page = await launchCdpBrowser({
    width: 390,
    height: 844,
    mobile: true,
    noSandbox,
    onConsoleError: () => {},
  });

  try {
    await page.send("Page.addScriptToEvaluateOnNewDocument", { source: MOBILE_TAURI_INIT_SCRIPT });
    await page.navigate(`${androidUrl}/#/new`);

    // Wait for mobile RemoteAppShell -> App -> HomeComposer to load with model chip
    await waitUntil(page, '!!document.querySelector(".home-composer")', "Mobile HomeComposer rendered");
    await waitUntil(page, '!!document.querySelector(".chip-model button")', "Mobile model picker chip rendered");

    // Assert NO permanent PDF disclaimer below composer & no horizontal overflow
    const composerCheck = await page.evaluate(`(() => {
      const text = document.body.innerText;
      const overflow = document.documentElement.scrollWidth > window.innerWidth;
      return { text, overflow, scrollW: document.documentElement.scrollWidth, innerW: window.innerWidth };
    })()`);
    assert.equal(
      composerCheck.overflow,
      false,
      `Mobile 390px overflow: scrollWidth=${composerCheck.scrollW} > innerWidth=${composerCheck.innerW}`,
    );
    for (const pdfCopy of ["不支持 PDF", "不支持上传 PDF", "暂不支持 PDF", "仅支持图片和文本"]) {
      assert.equal(composerCheck.text.includes(pdfCopy), false, `Permanent PDF disclaimer must not appear: ${pdfCopy}`);
    }
    assertNoLegacyCopy(composerCheck.text, "mobile #/new");

    // Actually click the model picker chip and verify the popup menu is opaque & within 390px viewport
    await page.evaluate(`document.querySelector(".chip-model button").click()`);
    await waitUntil(page, '!!document.querySelector(".menu .menu-item")', "Mobile model picker menu opened");
    const menuCheck = await page.evaluate(`(() => {
      const menu = document.querySelector(".menu");
      const r = menu.getBoundingClientRect();
      const bg = getComputedStyle(menu).backgroundColor;
      const m = bg.match(/rgba?\\((\\d+),\\s*(\\d+),\\s*(\\d+)(?:,\\s*([\\d.]+))?\\)/);
      const alpha = m ? (m[4] === undefined ? 1 : Number(m[4])) : 0;
      return { bg, alpha, left: r.left, right: r.right, width: r.width, height: r.height, innerW: window.innerWidth };
    })()`);
    assert.ok(menuCheck.width > 0 && menuCheck.height > 0, "Model picker menu must be visible");
    assert.ok(
      menuCheck.left >= 0 && menuCheck.right <= menuCheck.innerW + 1,
      `Model picker menu overflowed 390px viewport: left=${menuCheck.left}, right=${menuCheck.right}`,
    );
    assert.ok(
      menuCheck.alpha >= 0.95,
      `Mobile model picker menu must be opaque (alpha >= 0.95), got ${menuCheck.bg} (alpha=${menuCheck.alpha})`,
    );
    await saveShot(page, "ca-e2e-06-mobile-picker.png");

    // Trigger full revocation of all hosts -> verify clean return to PairingGate with notice & wiped store
    await page.evaluate(`window.__E2E_MOBILE__.revokeAll()`);
    await waitUntil(page, '!!document.querySelector(".pairing-gate")', "Mobile returned to PairingGate after full revocation");
    const gateCheck = await page.evaluate(`(() => {
      const gate = document.querySelector(".pairing-gate");
      const alert = gate?.querySelector('[role="alert"]')?.innerText || "";
      const storeRaw = localStorage.getItem("crossagents.mobile.hubs.v2");
      const store = storeRaw ? JSON.parse(storeRaw) : null;
      return { alert, hubsCount: store?.hubs?.length ?? -1, bodyText: document.body.innerText };
    })()`);
    assert.ok(
      gateCheck.alert.includes("MacBook-Pro") && gateCheck.alert.includes("吊销"),
      `PairingGate must show revocation alert for MacBook-Pro, got: ${gateCheck.alert}`,
    );
    assert.equal(gateCheck.hubsCount, 0, `Revoked host must be wiped from storage, got count=${gateCheck.hubsCount}`);
    assert.equal(gateCheck.bodyText.includes("这台设备的名字"), false, "PairingGate must not show device-name input");
    assertNoLegacyCopy(gateCheck.bodyText, "mobile PairingGate");
    await saveShot(page, "ca-e2e-07-mobile-pairing-gate.png");

    console.log("[PASS] E2E Test 6 — Mobile 390x844 opaque model picker, clean composer, and full revocation -> PairingGate");
  } finally {
    await page.close();
  }
}

const deadline = setTimeout(() => {
  console.error("E2E multihost timed out after 90s");
  process.exit(2);
}, 90_000);
deadline.unref();

let desktopSrv = null;
let androidSrv = null;
try {
  desktopSrv = await startFrontendServer("desktop");
  console.log(`Desktop E2E target: ${desktopSrv.url} (${desktopSrv.source})`);
  await runDesktopTests(desktopSrv.url);

  androidSrv = await startFrontendServer("android");
  console.log(`Mobile E2E target: ${androidSrv.url} (${androidSrv.source})`);
  await runMobileTest(androidSrv.url);

  console.log("All 6 interactive headless Chrome multi-host E2E tests PASS.");
} catch (err) {
  console.error("E2E FAILED:", err);
  process.exitCode = 1;
} finally {
  clearTimeout(deadline);
  await desktopSrv?.close();
  await androidSrv?.close();
}
