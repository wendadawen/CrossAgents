import { proDomain } from "./domain-fixture.mjs";

/**
 * Init script for Mobile Test 6 (Android shell: real `installRemoteBridge("android")` +
 * real `TauriNativeIrohTransport` + real `RemoteAppShell` + real `PairingGate`).
 */
export const MOBILE_TAURI_INIT_SCRIPT = `(() => {
  const nowIso = () => new Date().toISOString();
  const domain = ${JSON.stringify(proDomain())};
  const HUBS_KEY_V2 = "crossagents.mobile.hubs.v2";

  // Pre-seed 1 paired Mac host into mobile v2 storage.
  localStorage.setItem(
    HUBS_KEY_V2,
    JSON.stringify({
      activeId: "mac-pro-mobile",
      hubs: [
        {
          id: "mac-pro-mobile",
          hubId: "hub-pro-uuid",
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
              hub_id: "hub-pro-uuid",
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
          if (args.method === "GET" && path === "/v1/agents") return jsonReply(200, { agents: domain.agents });
          if (args.method === "GET" && path.startsWith("/v1/agents/") && path.endsWith("/execution")) return jsonReply(200, { execution: null });
          if (args.method === "GET" && path.startsWith("/v1/agents/") && path.endsWith("/transcript")) {
            const aid = decodeURIComponent(path.split("/")[3]);
            const transcript = domain.transcripts[aid];
            if (!transcript) return jsonReply(404, { error: { code: "not_found", message: "agent not found" } });
            return jsonReply(200, {
              ...transcript,
              driver: "claude-native",
              capabilities: PLUGINS[0].capabilities,
              delivery: { state: "idle", queued: 0 },
              usage: null,
              conversation_cost_usd: null,
              last_seq: 12,
            });
          }
          if (args.method === "GET" && path === "/v1/runs") return jsonReply(200, { runs: domain.runs });
          if (args.method === "GET" && path === "/v1/works") return jsonReply(200, { works: domain.works });
          if (args.method === "GET" && path === "/v1/works/w-pro-1") {
            return jsonReply(200, {
              work: domain.works[0],
              runs: domain.runs,
              history: [],
              rounds: [{ run_id: "r-pro-1", round: 1, deleted: false, activity: "stalled" }],
            });
          }
          if (args.method === "GET" && path === "/v1/runs/r-pro-1") {
            return jsonReply(200, { run: domain.runs[0], tasks: [], round: 1, activity: "stalled" });
          }
          if (args.method === "GET" && path === "/v1/questions") return jsonReply(200, { items: [] });
          if (args.method === "GET" && path === "/v1/plugins") return jsonReply(200, { plugins: PLUGINS });
          if (args.method === "GET" && path === "/v1/quota") return jsonReply(200, QUOTA);
          if (args.method === "GET" && path === "/v1/devices") return jsonReply(200, { devices: [] });
          if (args.method === "GET" && path === "/v1/terminals") return jsonReply(200, { terminals: [] });
          if (args.method === "GET" && path === "/v1/notes") return jsonReply(200, { notes: [] });
          if (args.method === "GET" && path === "/v1/history") return jsonReply(200, { history: [] });
          if (args.method === "GET" && path === "/v1/session-candidates") return jsonReply(200, { candidates: [] });
          if (args.method === "GET" && path === "/v1/background") return jsonReply(200, { reminders: [], watches: [], verifying: [] });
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
            id: crypto.randomUUID(),
            ts: nowIso(),
            schema: 1,
            type: "device.revoked",
            data: { device: { id: "dev-mobile-pro", name: "我的 Android", level: "admin", created_at: nowIso(), os: "android" } },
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
