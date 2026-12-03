import { RENDERING_TURN, ROUND_STARTED } from "./transcript-fixture.mjs";

/**
 * Shared init script injected before page boot for Desktop Tests 1-5.
 * Implements a real stateful 2-Host `window.__TAURI__.core` backend consumed by the real
 * `installTauriBridge()` in `apps/gui/src/tauriBridge.ts`.
 */
export const DESKTOP_TAURI_INIT_SCRIPT = `(() => {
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
        makeAgent("a-lead-1", "Team-Lead", "多端统一时间线与架构重构专项任务", "/Users/dev/pro-repo"),
      ],
      works: [
        {
          id: "w-pro-1",
          title: "多端统一时间线与架构重构专项任务",
          repo: "/Users/dev/pro-repo",
          lead: "a-lead-1",
          team: ["a-lead-1", "a-pro-1"],
          created_at: nowIso(),
          updated_at: nowIso(),
        },
      ],
      runs: [
        {
          origin_chat_id: null,
          work_id: "w-pro-1",
          continuation: null,
          id: "r-pro-1",
          title: "多端统一时间线与架构重构专项任务",
          request: "完成多端同步引擎与团队顶栏统一优化",
          planner: "a-lead-1",
          status: "running",
          config: {
            worker: "a-pro-1",
            reviewer: null,
            auto_approve: false,
            max_attempts: 3,
            team: ["a-lead-1", "a-pro-1"],
            policy: {
              continuation: null,
              plan_approval: "auto",
              land: "auto",
              human_ask: "wait",
              ask_timeout_minutes: 30,
              spawn: false,
              max_agents: 2,
              spawn_models: null,
              approvals: "auto",
            },
          },
          repo: "/Users/dev/pro-repo",
          base_branch: "main",
          branch: "ca/r-pro-1",
          mode: { lead: "worktree", vcs: "git", owner: "hub", retain: "keep" },
          error: null,
          plan: [],
          plan_attempts: 0,
          checks: { state: "idle", results: [] },
          landing: null,
          created_at: nowIso(),
          updated_at: nowIso(),
        },
      ],
      // Open kind="notice" question must NOT inflate waitingCount.
      questions: [
        {
          id: "q-notice-1",
          from: "a-pro-1",
          run_id: null,
          task_id: null,
          kind: "notice",
          status: "open",
          text: "系统提示：编译已完成",
          detail: null,
          options: [],
          default: null,
          timeout_at: null,
          answer: null,
          answered_at: null,
          action: null,
          created_at: nowIso(),
        },
      ],
      devices: [
        {
          id: "dev-phone-1",
          name: "我的 iPhone",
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
      api: "v3",
      pid: 4242,
      home: "/Users/dev/.crossagents",
      started_at: nowIso(),
      features: ["git", "work", "apply", "link", "devices", "terminal", "browser"],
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
      pushHubEvent({ type: "hub.changed", data: { id: host.hubId } });
      return jsonReply(200, infoPayload(host));
    }
    if (method === "GET" && path === "/v1/agents") return jsonReply(200, { agents: host.agents.map((agent) => ({ ...agent, unguarded: false, delivery: { state: "idle", queued: 0 }, now: null })) });
    if (method === "GET" && path.startsWith("/v1/agents/") && path.endsWith("/execution")) return jsonReply(200, { execution: null });
    if (method === "GET" && path.startsWith("/v1/agents/") && path.endsWith("/transcript")) {
      const aid = decodeURIComponent(path.split("/")[3]);
      const ag = host.agents.find((a) => a.id === aid) || host.agents[0];
      return jsonReply(200, {
        agent: ag,
        driver: "claude-native",
        capabilities: PLUGINS[0].capabilities,
        delivery: { state: "idle", queued: 0 },
        entries:
          aid === "a-pro-1"
            ? [
                {
                  kind: "notice",
                  id: "n-startup-1",
                  seq: 11,
                  at: nowIso(),
                  level: "warn",
                  message: "MCP server startup warning: demo-server timed out",
                },
                ${JSON.stringify(RENDERING_TURN)},
              ]
            : aid === "a-lead-1" ? [${JSON.stringify(ROUND_STARTED)}] : [],
        usage: null,
        work_id: aid === "a-lead-1" ? "w-pro-1" : null,
        team: aid === "a-lead-1" ? ["a-lead-1", "a-pro-1"] : [],
        last_seq: 12,
      });
    }
    if (method === "GET" && path === "/v1/runs") return jsonReply(200, { runs: host.runs || [] });
    if (method === "GET" && path === "/v1/works") return jsonReply(200, { works: host.works || [] });
    if (method === "GET" && path.startsWith("/v1/works/") && path.split("/").length === 4) {
      const wid = decodeURIComponent(path.split("/")[3]);
      const work = (host.works || []).find((w) => w.id === wid);
      if (!work) return jsonReply(404, { error: { code: "not_found", message: "work not found" } });
      const runs = (host.runs || []).filter((r) => r.work_id === wid);
      return jsonReply(200, { work, runs, history: [], rounds: runs.map((run, index) => ({ run_id: run.id, round: index + 1, deleted: false, activity: "stalled" })) });
    }
    if (method === "GET" && path.startsWith("/v1/runs/") && path.split("/").length === 4) {
      const rid = decodeURIComponent(path.split("/")[3]);
      const run = (host.runs || []).find((r) => r.id === rid);
      if (!run) return jsonReply(404, { error: { code: "not_found", message: "run not found" } });
      return jsonReply(200, { run, round: 1, tasks: [], activity: "stalled" });
    }
    if (method === "GET" && path === "/v1/questions") return jsonReply(200, { items: host.questions });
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
        case "connection_pair_code": {
          const raw = String(args.code || "").trim();
          if (raw.startsWith("ca1-")) {
            const b64 = raw.slice(4).replace(/-/g, "+").replace(/_/g, "/");
            const payload = JSON.parse(atob(b64));
            if (payload && payload.s === "self-secret") {
              throw new Error("不能使用配对码配对当前本机，请直接使用「一键连接本机」。");
            }
          }
          return buildConnectionState();
        }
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
      revokedNotice = "Hub「" + name + "」的客户端授权已被吊销，已自动移除";
      // Trigger immediate refresh on desktop bridge so UI updates immediately without waiting for poll
      void window.crossagents?.connection?.get();
    },
    getState() {
      return { activeHostId, hostOrder, revokedNotice };
    },
  };
})();`;
