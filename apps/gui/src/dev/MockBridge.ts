// Compact in-memory CrossAgentsBridge for `npm run preview:mock` and screenshot/browser regressions.
import { API_VERSION, type HubEvent } from "../hubEvents";
import type { Account } from "@bindings/Account";
import type { CreateAccountRequest } from "@bindings/CreateAccountRequest";
import type { LandMode } from "@bindings/LandMode";
import type { NetworkOverview } from "@bindings/NetworkOverview";
import type { PluginInfo } from "@bindings/PluginInfo";
import type { UpdateWorkPermissionRequest } from "@bindings/UpdateWorkPermissionRequest";
import type { UpdateAccountRequest } from "@bindings/UpdateAccountRequest";
import type { CrossAgentsBridge, HubResponse, LocalHubStatus, RemoteClientBridge, RemoteClientSnapshot, UpdateState } from "../bridge";
import { FEATURES, operationOf } from "../lib/featureModel";
import { teamPermissionValue } from "../lib/permission";
import { createMockBrowser, type MockBrowser } from "./browser.mock";
import { mockContent, mockResolve, mockSearch, mockStatus, mockTree } from "./files.mock";
import { HUB_MACHINE, uid } from "./fixtures";
import { createMockConnection, type MockConnection } from "./mockConnection";
import { activityCounts } from "./mockDerived";
import type { MockState, Payload } from "./mockState";
import { MockAgents } from "./mockAgents";
import { json, notFound } from "./mockResponse";

const TINY_PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
const FILES_ROUTE = /^\/v1\/(?:agents\/[^/]+|runs\/[^/]+(?:\/tasks\/[^/]+)?)\/files\/(tree|content|status|search|resolve)$/;
const encode = (text: string) => btoa(String.fromCharCode(...new TextEncoder().encode(text)));

export type Step = { at: number; event?: Payload; act?: (s: MockState, bridge: MockBridge) => void };

export class MockBridge implements CrossAgentsBridge {
  private seq = 1000;
  private hubName?: string;
  private appliedRuns = new Set<string>();
  private events = new Set<(data: string) => void>();
  private readonly agents: MockAgents;
  private statuses = new Set<(status: string) => void>();
  private timers: ReturnType<typeof setTimeout>[] = [];
  private started = false;
  readonly connection: MockConnection;
  readonly browser: MockBrowser;
  remoteClient?: RemoteClientBridge;
  private update: UpdateState = { state: "latest", current: __BUILD__.version, checked_at: new Date().toISOString() };
  private updateListeners = new Set<(state: UpdateState) => void>();
  private localHubState: LocalHubStatus;
  private linkSince = Date.now();
  private linkRelay?: string;
  private linkInvites = 0;
  private terminals = new Map<string, { info: Record<string, unknown>; log: string; line: string; connection?: string; relayed: boolean }>();
  private terminalListeners = new Set<(id: string, data: string) => void>();

  constructor(readonly state: MockState, private script: Step[] = []) {
    this.agents = new MockAgents(state, (event) => this.emit(event), () => this.seq, (act, delay) => { this.timers.push(setTimeout(act, delay)); });
    this.connection = createMockConnection(state.connection ?? {});
    this.localHubState = state.localHub ?? {
      installed: true,
      running: true,
      url: "http://127.0.0.1:4789",
      hubId: "mock-hub-local",
      hostname: HUB_MACHINE.hostname,
      runningVersion: __BUILD__.version,
      bundledVersion: __BUILD__.version,
      updateAvailable: false,
    };
    this.browser = createMockBrowser({ delay: state.browserDelay });
    if (state.update) this.update = state.update;
    if (state.remote) {
      const snapshot: RemoteClientSnapshot = { platform: "android", pairing: null, ...state.remote };
      const noopAsync = async () => {};
      this.remoteClient = {
        platform: "android",
        getSnapshot: () => snapshot,
        onSnapshot: () => () => {},
        getClientName: () => snapshot.clientName ?? "Mock Android",
        setClientName: noopAsync,
        pairWithRecord: noopAsync,
        switchHost: noopAsync,
        renameHost: noopAsync,
        reconnectHost: noopAsync,
        forgetHost: noopAsync,
        dismissRevokedNotice: () => {},
        reconnectNow: noopAsync,
        runRelayDiagnostics: async () => [],
        getPushSupport: () => ({ supported: false, reason: "mock" }),
        getCurrentPushEndpoint: async () => null,
        enableWebPush: async () => "",
        disableWebPush: noopAsync,
        sendTestPush: async () => ({ sent: 0, failed: 0 }),
        forceRefreshPwa: noopAsync,
      };
    }
  }

  async request(method: string, path: string, body: string | null): Promise<HubResponse> {
    await new Promise((r) => setTimeout(r, 30));
    try {
      return this.route(method, path, body ? JSON.parse(body) : undefined);
    } catch (err) {
      return json(500, { error: { code: "internal", message: `mock: ${err}` } });
    }
  }

  updates = {
    get: async () => this.update,
    check: async () => this.update,
    install: () => this.setUpdate({ state: "error", current: __BUILD__.version, message: "mock: 不会真的安装", checked_at: new Date().toISOString() }),
    onState: (l: (s: UpdateState) => void) => { this.updateListeners.add(l); return () => this.updateListeners.delete(l); },
  };
  private setUpdate(state: UpdateState) { this.update = state; this.updateListeners.forEach((l) => l(state)); }

  readonly localHub = {
    status: async () => this.localHubState,
    start: async () => (this.localHubState = { ...this.localHubState, installed: true, running: true, url: this.localHubState.url ?? "http://127.0.0.1:4789", updateAvailable: false }),
    stop: async () => (this.localHubState = { ...this.localHubState, running: false, updateAvailable: false }),
    restart: async () => (this.localHubState = {
      ...this.localHubState,
      installed: true,
      running: true,
      url: this.localHubState.url ?? "http://127.0.0.1:4789",
      runningVersion: this.localHubState.bundledVersion ?? __BUILD__.version,
      updateAvailable: false,
    }),
    connect: async () => this.connection.get(),
  };

  startEvents() {
    if (this.started) return;
    this.started = true;
    this.statuses.forEach((l) => l("connecting"));
    setTimeout(() => {
      this.statuses.forEach((l) => l("connected"));
      for (const step of this.script) this.timers.push(setTimeout(() => this.play(step), step.at));
    }, 80);
  }
  onEvent = (l: (d: string) => void) => { this.events.add(l); return () => this.events.delete(l); };
  onStatus = (l: (s: string) => void) => { this.statuses.add(l); return () => this.statuses.delete(l); };
  onTerminal = (l: (id: string, data: string) => void) => { this.terminalListeners.add(l); return () => this.terminalListeners.delete(l); };
  terminalStart(id: string, connection: string) {
    const t = this.terminals.get(id);
    if (!t) return this.terminalListeners.forEach((l) => l(id, JSON.stringify({ type: "gone" })));
    t.relayed = true; t.connection = connection;
    setTimeout(() => {
      this.terminalListeners.forEach((l) => l(id, JSON.stringify({ type: "snapshot", data: encode(t.log), cols: t.info.cols, rows: t.info.rows })));
      this.terminalListeners.forEach((l) => l(id, JSON.stringify({ type: "writer", connection })));
    }, 30);
  }
  terminalStop(id: string) { const t = this.terminals.get(id); if (t) t.relayed = false; }
  async openPath() { return { copy: false }; }
  async listOpenApps() { return [{ id: "default", label: "默认程序" }, { id: "reveal", label: "在访达中显示" }]; }
  setTheme() {}

  private play(step: Step) { step.act?.(this.state, this); if (step.event) this.emit(step.event); }

  emit(payload: Payload) {
    const event = { seq: ++this.seq, id: uid(), ts: new Date().toISOString(), schema: 1, ...payload } as HubEvent;
    this.fold(event);
    const data = JSON.stringify(event);
    this.events.forEach((l) => l(data));
  }

  private fold(e: HubEvent) {
    const s = this.state;
    if (e.type === "task.status_changed") { const t = s.runs.flatMap((d) => d.tasks).find((x) => x.id === e.data.id); if (t) { t.status = e.data.to; t.updated_at = e.ts; } }
    else if (e.type === "run.status_changed") { const r = s.runs.find((d) => d.run.id === e.data.id); if (r) { r.run.status = e.data.to; r.run.updated_at = e.ts; if (e.data.from !== e.data.to) r.run.pending_since = e.data.to === "awaiting_approval" ? e.ts : null; } }
    else if (e.type === "human.asked") s.questions.push(e.data.item);
    this.agents.observe(e);
  }

  private linkStatus() {
    const link = this.state.link;
    const enabled = !!link?.enabled;
    const online = enabled && !link?.stuck && Date.now() - this.linkSince >= (link?.startMs ?? 1200);
    return {
      enabled, state: !enabled ? "off" : online ? "online" : "starting",
      ...(enabled ? { endpoint: "5f1c0a3e9b7d42c8a6e1f0b9d3c7e2a48b6f1d0c9e3a7b5d2f8c4e6a1b9d0f3e", relay: this.linkRelay ?? "https://relay.example.com/" } : {}),
      relay_connected: online, ...(this.linkRelay ? { custom_relay: this.linkRelay } : {}), ...(enabled && link?.proxy ? { proxy: link.proxy } : {}), pending_invites: this.linkInvites,
    };
  }

  private infoBody() {
    const s = this.state;
    const features = s.features === null ? undefined : (s.features ?? FEATURES);
    return {
      version: s.version ?? __BUILD__.version, commit: __BUILD__.commit,
      machine: { os: HUB_MACHINE.os, hostname: this.hubName ?? HUB_MACHINE.hostname },
      debug: false, api: s.api ?? API_VERSION, pid: 0, home: "（mock 模式，无 hub）", started_at: new Date().toISOString(),
      summary: activityCounts(this.state),
      ...(features ? { features } : {}),
    };
  }

  private route(method: string, path: string, body: unknown): HubResponse {
    const s = this.state;
    const url = new URL(path, "http://mock");
    const p = url.pathname;
    let m: RegExpMatchArray | null;

    const refused = s.forbidden?.[operationOf(method, p) ?? ""];
    if (refused) return json(403, { error: { code: "forbidden", message: refused } });
    if (method === "DELETE" && /^\/v1\/devices\/[^/]+$/.test(p) && s.revokeForbidden) return json(403, { error: { code: "forbidden", message: s.revokeForbidden } });

    const term = this.terminalRoute(method, p, body);
    if (term) return term;
    const agentResponse = this.agents.route(method, url, body);
    if (agentResponse) return agentResponse;

    if (method === "GET") {
      if (p === "/v1/info") return json(200, this.infoBody());
      if ((m = p.match(/^\/v1\/agents\/[^/]+\/files\/image$/))) return json(200, { path: url.searchParams.get("path") ?? "", mime: "image/png", size: 68, data: TINY_PNG });
      if ((m = p.match(/^\/v1\/agents\/[^/]+\/files\/media$/))) return json(200, { path: url.searchParams.get("path") ?? "", name: "file", mime: "text/plain", kind: "text", size: 0, offset: 0, data: "", eof: true });
      if ((m = p.match(/^\/v1\/agents\/[^/]+\/attachments\/([^/]+)$/))) { const f = s.files.get(decodeURIComponent(m[1])); return f ? json(200, { id: m[1], mime: f.mime, size: Math.floor((f.data.length * 3) / 4), data: f.data, offset: 0, eof: true }) : notFound("attachment"); }
      if ((m = p.match(/^\/v1\/runs\/([^/]+)$/))) { const d = s.runs.find((x) => x.run.id === m![1]); return d ? json(200, d) : notFound("run"); }
      if ((m = p.match(/^\/v1\/runs\/([^/]+)\/diff$/))) { const d = s.runs.find((x) => x.run.id === m![1]); return d ? json(200, { base: d.run.base_branch, head: d.run.branch, diff: s.runDiffs.get(d.run.id) ?? "", truncated: false }) : notFound("run"); }
      if ((m = p.match(/^\/v1\/runs\/([^/]+)\/integration$/))) return json(200, { outcome: "ok", snapshot: "base", integration: "worker", applied: this.appliedRuns.has(m[1]) ? "worker" : null });
      if ((m = p.match(/^\/v1\/(runs|agents)\/([^/]+)\/graph$/))) {
        const id = m[1] === "runs" ? s.runs.find((x) => x.run.id === m![2])?.run.id : this.agents.agentId(m[2]);
        if (!id) return notFound(m[1]);
        return json(200, { base: "main", head: "HEAD", commits: [], truncated: false });
      }
      if ((m = p.match(/^\/v1\/(runs|agents)\/([^/]+)\/commits\/([^/]+)\/diff$/))) return json(200, { base: "", head: m[3], diff: "", truncated: false });
      if ((m = p.match(FILES_ROUTE)) && m[1] !== "resolve") {
        if (m[1] === "status") return json(200, mockStatus());
        if (m[1] === "search") return json(200, mockSearch(url.searchParams.get("q") ?? "", url.searchParams.get("all") === "true"));
        const at = url.searchParams.get("path") ?? "";
        if (m[1] === "tree") { const t = mockTree(at, url.searchParams.get("all") === "true"); return t ? json(200, t) : notFound(at); }
        const f = mockContent(at); return f ? json(200, f) : notFound(at);
      }
      if (p === "/v1/runs") return json(200, { runs: s.runs.map((d) => d.run) });
      if (p === "/v1/works") return json(200, { works: s.works ?? [] });
      if ((m = p.match(/^\/v1\/works\/([^/]+)$/))) {
        const id = decodeURIComponent(m[1]); const work = (s.works ?? []).find((w) => w.id === id);
        if (!work) return notFound("work");
        return json(200, { work, runs: s.runs.filter((d) => d.run.work_id === id).map((d) => d.run), history: [] });
      }
      if (p === "/v1/questions") return json(200, { items: s.questions.filter((q) => url.searchParams.get("all") || q.status === "open") });
      if (p === "/v1/notes") return json(200, { notes: s.notes });
      if (p === "/v1/background") return json(200, s.background ?? { reminders: [], watches: [], verifying: [] });
      if (p === "/v1/quota") return json(200, s.quota);
      if (p === "/v1/devices") return json(200, { devices: s.devices ?? [] });
      if (p === "/v1/link") return json(200, this.linkStatus());
      if (p === "/v1/network") return json(200, this.mockNetworkOverview());
      if (p === "/v1/egress/candidates") return json(200, { candidates: this.mockNetworkOverview().candidates });
      if (p === "/v1/dirs") {
        const target = url.searchParams.get("path")?.trim() || "/Users/dev/work";
        const parent = target.includes("/") ? target.replace(/\/[^/]+$/, "") || "/" : undefined;
        return json(200, { os: HUB_MACHINE.os, path: target, parent, dirs: [{ name: "crossagents", path: `${target.replace(/\/+$/, "")}/crossagents`, is_git: true }], truncated: false });
      }
      if (p === "/v1/plugins") return json(200, { plugins: s.plugins });
      if (p === "/v1/session-candidates") return json(200, { sessions: s.sessions ?? [] });
      if (p === "/v1/search/sessions") return json(200, { query: url.searchParams.get("q") ?? "", hits: [] });
      return notFound(p);
    }

    if (method === "POST") {
      if ((m = p.match(FILES_ROUTE)) && m[1] === "resolve") return json(200, { entries: mockResolve((body as { paths: string[] }).paths ?? []) });
      if (p === "/v1/hub/name") { this.hubName = ((body as { name?: string })?.name ?? "").trim() || undefined; this.emit({ type: "hub.changed", data: { id: "local" } }); return json(200, this.infoBody()); }
      if (p === "/v1/devices/self/name") {
        const next = ((body as { name?: string })?.name ?? "").trim();
        const dev = (s.devices ?? []).find((d) => d.id === "dev-mock") ?? (s.devices ?? [])[0];
        if (!dev) return notFound("device");
        if (next) dev.name = next;
        this.emit({ type: "device.updated", data: { device: { ...dev } } });
        return json(200, dev);
      }
      if ((m = p.match(/^\/v1\/runs\/([^/]+)\/(approve|reject|cancel)$/))) { const d = s.runs.find((x) => x.run.id === m![1]); if (!d) return notFound("run"); const to = m[2] === "approve" ? "running" : m[2] === "reject" ? "planning" : "cancelled"; this.emit({ type: "run.status_changed", data: { id: d.run.id, from: d.run.status, to, note: null } }); return json(200, d); }
      if ((m = p.match(/^\/v1\/runs\/([^/]+)\/land$/))) { const d = s.runs.find((x) => x.run.id === m![1]); if (!d) return notFound("run"); const mode = (body as { mode: LandMode }).mode; const reference = mode === "pr" ? "https://example.test/pull/1" : "7c1e9d2"; d.run.landed = { mode, by: "person", reference, at: new Date().toISOString() }; d.run.delivery = { state: mode === "pr" ? "pr_opened" : mode === "squash" ? "squashed" : "merged", reference, target: d.run.base_branch, version: null, verification: "unverified" }; d.run.pending_since = null; this.emit({ type: "run.status_changed", data: { id: d.run.id, from: d.run.status, to: d.run.status, note: null } }); return json(200, d); }
      if ((m = p.match(/^\/v1\/runs\/([^/]+)\/apply$/))) { this.appliedRuns.add(m[1]); return json(200, { outcome: "applied", files: ["src/example.ts"], own_changes: ["src/example.ts"] }); }
      if ((m = p.match(/^\/v1\/questions\/([^/]+)\/(answer|dismiss)$/))) { const q = s.questions.find((x) => x.id === m![1]); if (q) { q.status = m[2] === "answer" ? "answered" : "dismissed"; q.answer = (body as { answer?: string })?.answer ?? null; this.emit(m[2] === "answer" ? { type: "human.answered", data: { item: q } } : { type: "human.dismissed", data: { id: q.id } }); } return json(m[2] === "answer" ? 200 : 204, q); }
      if (p === "/v1/network" || p === "/v1/network/probe") { const req = (body ?? {}) as { default_proxy?: string | null; cn_guard_providers?: string[] }; s.network ??= { cn_guard_providers: ["claude", "codex", "antigravity"] }; if (req.default_proxy !== undefined) s.network.default_proxy = req.default_proxy ?? undefined; if (req.cn_guard_providers !== undefined) s.network.cn_guard_providers = req.cn_guard_providers; return json(200, this.mockNetworkOverview()); }
      if (p === "/v1/link") { const req = (body ?? {}) as { enabled?: boolean; relay?: string }; s.link = { ...(s.link ?? {}), enabled: !!req.enabled }; this.linkSince = Date.now(); this.linkRelay = req.relay?.trim() || undefined; return json(200, this.linkStatus()); }
      if (p === "/v1/link/invites") { this.linkInvites += 1; return json(200, { code: mockInviteCode(this.linkRelay), expires_at: new Date(Date.now() + 30 * 60_000).toISOString() }); }
      if (p === "/v1/accounts") {
        const req = body as CreateAccountRequest;
        const account: Account = { id: req.id.trim(), provider: req.provider, label: req.label || req.id, home: `/Users/dev/.crossagents/accounts/${req.id}`, created_at: new Date().toISOString() };
        s.quota.accounts.push({ account, status: { logged_in: Boolean(req.api?.key), auth_mode: req.api ? "api_key" : null, email: null, plan: null, subscription_until: null, rate_limits: [], limit_reached: false, credits: null, limits: [], reset_credits: [], source: "snapshot", as_of: new Date().toISOString(), note: null, login_unknown: false }, models: [], agents: [] });
        this.emit({ type: "account.created", data: { account } });
        return json(201, account);
      }
      if ((m = p.match(/^\/v1\/accounts\/([^/]+)\/update$/))) { const row = s.quota.accounts.find((a) => a.account.id === decodeURIComponent(m![1])); if (!row) return notFound("account"); const req = body as UpdateAccountRequest; if (req.label) row.account.label = req.label; this.emit({ type: "account.quota_updated", data: { id: row.account.id } }); return json(200, row.account); }
      if ((m = p.match(/^\/v1\/plugins\/([^/]+)\/models$/))) {
        const pl = s.plugins.find((x) => x.name === decodeURIComponent(m![1]));
        if (!pl) return notFound("plugin");
        const selection = (body as { selection: PluginInfo["selection"] }).selection;
        pl.selection = selection;
        pl.models = selection.mode === "all" ? [...pl.all_models] : selection.mode === "none" ? [] : pl.all_models.filter((x) => selection.models.includes(x));
        return json(200, pl);
      }
      if ((m = p.match(/^\/v1\/works\/([^/]+)\/archive$/))) {
        const w = (s.works ?? []).find((x) => x.id === decodeURIComponent(m![1]));
        if (!w) return notFound("work");
        w.archived_at = (body as { archived: boolean }).archived ? new Date().toISOString() : undefined;
        this.emit({ type: "work.updated", data: { work: { ...w } } });
        return json(200, w);
      }
      return json(204);
    }

    if (method === "PUT" && (m = p.match(/^\/v1\/works\/([^/]+)\/team-permission$/))) {
      const work = (s.works ?? []).find(w => w.id === decodeURIComponent(m![1]));
      if (!work) return notFound("work");
      const { permission } = body as UpdateWorkPermissionRequest;
      if (permission !== null && permission !== "guard" && permission !== "deny" && permission !== "bypass") {
        return json(400, { error: { code: "bad_request", message: "Invalid permission" } });
      }
      work.team_permission = teamPermissionValue(permission);
      work.updated_at = new Date().toISOString();
      this.emit({ type: "work.updated", data: { work: { ...work } } });
      return json(200, work);
    }

    if (method === "DELETE") {
      if ((m = p.match(/^\/v1\/devices\/([^/]+)$/))) {
        const idx = (s.devices ?? []).findIndex((x) => x.id === decodeURIComponent(m![1]));
        if (idx < 0) return notFound("device");
        const [removed] = s.devices!.splice(idx, 1);
        return json(200, removed);
      }
      if ((m = p.match(/^\/v1\/runs\/([^/]+)$/))) { s.runs = s.runs.filter((x) => x.run.id !== m![1]); this.emit({ type: "run.deleted", data: { run_id: m[1] } }); return json(200, { agents: { returned: [], archived: [] }, worktrees: [], branches: [], warnings: [] }); }
      return json(204);
    }
    return json(405, { error: { code: "bad_request", message: `${method} ${p}` } });
  }

  private terminalRoute(method: string, p: string, body: unknown): HubResponse | undefined {
    if (p === "/v1/terminals" && method === "GET") return json(200, { terminals: [...this.terminals.values()].map((t) => t.info) });
    if (p === "/v1/terminals" && method === "POST") {
      const req = body as { cwd: string; project?: string; cols: number; rows: number };
      const id = crypto.randomUUID();
      const info = { id, tier: "user", project: req.project ?? null, cwd: req.cwd, shell: "mock", cols: req.cols, rows: req.rows, created_at: new Date().toISOString(), exited: false, exit_code: null, connections: 0, node: null };
      this.terminals.set(id, { info, log: "mock 终端（只回显）\r\n> ", line: "", relayed: false });
      return json(201, info);
    }
    const m = /^\/v1\/terminals\/([^/]+)(?:\/(input|resize|takeover))?$/.exec(p);
    if (!m) return undefined;
    const term = this.terminals.get(m[1]);
    if (!term) return notFound("terminal");
    if (method === "DELETE") { this.terminals.delete(m[1]); return { status: 204, body: "" }; }
    if (m[2] === "input") return json(200, { acked: (body as { seq: number }).seq });
    return { status: 204, body: "" };
  }

  private mockNetworkOverview(): NetworkOverview {
    const net = this.state.network ?? {};
    const cnGuard = net.cn_guard_providers ?? ["claude", "codex", "antigravity"];
    const candidates = [
      { value: "direct", label: "直连", source: "direct", ip: "192.0.2.44", country: "CN", asn: "AS45090", latency_ms: 42 },
      { value: "http://127.0.0.1:7890", label: "本机 :7890", source: "local", ip: "198.51.100.23", country: "US", asn: "AS13335", latency_ms: 85 },
      ...(net.extra_candidates ?? []),
    ];
    return {
      default_proxy: net.default_proxy, detected_system_proxy: "http://127.0.0.1:7890", cn_guard_providers: cnGuard, candidates,
      default_exit: { ip: "198.51.100.23", country: "US", asn: "AS13335", latency_ms: 85, via_proxy: net.default_proxy !== "direct", checked_at: new Date().toISOString() },
      accounts: this.state.quota.accounts.map(({ account, status }) => ({
        account_id: account.id, provider: account.provider, label: account.label, email: status.email ?? undefined, plan: status.plan ?? undefined,
        logged_in: status.logged_in, proxy: account.proxy, effective_proxy: account.proxy ?? net.default_proxy, cn_guard: cnGuard.includes(account.provider),
        exit: { ip: "198.51.100.23", country: "US", asn: "AS13335", via_proxy: (account.proxy ?? net.default_proxy) !== "direct", latency_ms: 85, checked_at: new Date().toISOString() },
      })),
    };
  }
}

export function mockInviteCode(relay?: string): string {
  const invite = { e: "5f1c0a3e9b7d42c8", r: relay ?? "https://relay.example.com/", a: ["192.168.1.20:51820"], s: "mock0secret", h: "DEV-CENTRE", x: Math.floor(Date.now() / 1000) + 1800 };
  return `ca1-${btoa(String.fromCharCode(...new TextEncoder().encode(JSON.stringify(invite)))).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "")}`;
}
