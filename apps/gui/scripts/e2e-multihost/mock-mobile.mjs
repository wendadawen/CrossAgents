import { RENDERING_TURN, ROUND_STARTED } from "./transcript-fixture.mjs";

/**
 * Init script for Mobile Test 6 (Android shell: real `installRemoteBridge("android")` +
 * real `TauriNativeIrohTransport` + real `RemoteAppShell` + real `PairingGate`).
 */
export const MOBILE_TAURI_INIT_SCRIPT = `(() => {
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
              version: "0.6.0",
              debug: false,
              api: "v3",
              pid: 5151,
              home: "/Users/dev/.crossagents",
              started_at: nowIso(),
              features: ["git", "work", "apply", "link", "devices"],
              machine: { os: "macos", hostname: "MacBook-Pro" },
              summary: { waiting_count: 0, running_count: 0 },
            });
          }
          if (args.method === "GET" && path === "/v1/agents") {
            return jsonReply(200, {
              agents: [
                {
                  id: "a-lead-1",
                  name: "Team-Lead",
                  name_source: "chosen",
                  topic: "多端统一时间线与架构重构专项任务",
                  archived_at: null,
                  plugin: "claude",
                  driver: null,
                  model: "claude-sonnet-4-5",
                  home: "/Users/dev/pro-repo",
                  cwd: "/Users/dev/pro-repo",
                  config: {},
                  status: "idle",
                  unguarded: false,
                  delivery: { state: "idle", queued: 0 },
                  now: null,
                  created_at: nowIso(),
                  updated_at: nowIso(),
                },
              ],
            });
          }
          if (args.method === "GET" && path.startsWith("/v1/agents/") && path.endsWith("/execution")) return jsonReply(200, { execution: null });
          if (args.method === "GET" && path.startsWith("/v1/agents/") && path.endsWith("/transcript")) {
            return jsonReply(200, {
              agent: {
                id: "a-lead-1",
                name: "Team-Lead",
                name_source: "chosen",
                topic: "多端统一时间线与架构重构专项任务",
                archived_at: null,
                plugin: "claude",
                driver: null,
                model: "claude-sonnet-4-5",
                home: "/Users/dev/pro-repo",
                cwd: "/Users/dev/pro-repo",
                config: {},
                status: "idle",
                created_at: nowIso(),
                updated_at: nowIso(),
              },
              driver: "claude-native",
              capabilities: PLUGINS[0].capabilities,
              delivery: { state: "idle", queued: 0 },
              entries: [${JSON.stringify(ROUND_STARTED)}, ${JSON.stringify(RENDERING_TURN)}],
              usage: null,
              work_id: "w-pro-1",
              team: ["a-lead-1"],
              last_seq: 12,
            });
          }
          if (args.method === "GET" && path === "/v1/runs") {
            return jsonReply(200, {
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
                  config: { worker: "a-lead-1", reviewer: null, auto_approve: false, max_attempts: 3, team: ["a-lead-1"], policy: { continuation: null, plan_approval: "auto", land: "auto", human_ask: "wait", ask_timeout_minutes: 30, spawn: false, max_agents: 2, spawn_models: null, approvals: "auto" } },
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
            });
          }
          if (args.method === "GET" && path === "/v1/works") {
            return jsonReply(200, {
              works: [
                {
                  id: "w-pro-1",
                  title: "多端统一时间线与架构重构专项任务",
                  repo: "/Users/dev/pro-repo",
                  lead: "a-lead-1",
                  team: ["a-lead-1"],
                  created_at: nowIso(),
                  updated_at: nowIso(),
                },
              ],
            });
          }
          if (args.method === "GET" && path === "/v1/works/w-pro-1") {
            return jsonReply(200, {
              work: { id: "w-pro-1", title: "多端统一时间线与架构重构专项任务", repo: "/Users/dev/pro-repo", lead: "a-lead-1", team: ["a-lead-1"], created_at: nowIso(), updated_at: nowIso() },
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
                  config: { worker: "a-lead-1", reviewer: null, auto_approve: false, max_attempts: 3, team: ["a-lead-1"], policy: { continuation: null, plan_approval: "auto", land: "auto", human_ask: "wait", ask_timeout_minutes: 30, spawn: false, max_agents: 2, spawn_models: null, approvals: "auto" } },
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
              history: [],
              rounds: [{ run_id: "r-pro-1", round: 1, deleted: false, activity: "stalled" }],
            });
          }
          if (args.method === "GET" && path === "/v1/runs/r-pro-1") {
            return jsonReply(200, {
              run: {
                origin_chat_id: null,
                work_id: "w-pro-1",
                continuation: null,
                id: "r-pro-1",
                title: "多端统一时间线与架构重构专项任务",
                request: "完成多端同步引擎与团队顶栏统一优化",
                planner: "a-lead-1",
                status: "running",
                config: { worker: "a-lead-1", reviewer: null, auto_approve: false, max_attempts: 3, team: ["a-lead-1"], policy: { continuation: null, plan_approval: "auto", land: "auto", human_ask: "wait", ask_timeout_minutes: 30, spawn: false, max_agents: 2, spawn_models: null, approvals: "auto" } },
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
              tasks: [],
              round: 1,
              activity: "stalled",
            });
          }
          if (args.method === "GET" && path === "/v1/questions") return jsonReply(200, { items: [] });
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
