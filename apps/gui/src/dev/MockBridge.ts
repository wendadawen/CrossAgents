// Compact in-memory CrossAgentsBridge for `npm run preview:mock` and screenshot/browser regressions.
import { API_VERSION, conversationActivityAgent, type HubEvent } from "../hubEvents";
import type { Account } from "@bindings/Account";
import type { Agent } from "@bindings/Agent";
import type { AgentSettingsRequest } from "@bindings/AgentSettingsRequest";
import type { CreateAccountRequest } from "@bindings/CreateAccountRequest";
import type { CreateAgentRequest } from "@bindings/CreateAgentRequest";
import type { CursorMcpStatus } from "@bindings/CursorMcpStatus";
import type { LandMode } from "@bindings/LandMode";
import type { ListAgentsResponse } from "@bindings/ListAgentsResponse";
import type { NetworkOverview } from "@bindings/NetworkOverview";
import type { PluginInfo } from "@bindings/PluginInfo";
import type { RosterEntry } from "@bindings/RosterEntry";
import type { UpdateWorkPermissionRequest } from "@bindings/UpdateWorkPermissionRequest";
import type { SendMessageRequest } from "@bindings/SendMessageRequest";
import type { DeliveryStatus } from "@bindings/DeliveryStatus";
import type { Transcript } from "@bindings/Transcript";
import type { TimelineEntry } from "@bindings/TimelineEntry";
import type { UpdateAccountRequest } from "@bindings/UpdateAccountRequest";
import type { CrossAgentsBridge, HubResponse, LocalHubStatus, RemoteClientBridge, RemoteClientSnapshot, UpdateState } from "../bridge";
import { FEATURES, operationOf } from "../lib/featureModel";
import { compareInstants } from "../lib/listTime";
import { configWithPermission, permissionOf, teamPermissionValue } from "../lib/permission";
import { applyEvent } from "../state/session";
import { createMockBrowser, type MockBrowser } from "./browser.mock";
import { mockContent, mockResolve, mockSearch, mockStatus, mockTree } from "./files.mock";
import { capabilitiesOf, driverOf, HUB_MACHINE, uid } from "./fixtures";
import { contextParts, transcript } from "./transcriptFixtures";
import { createMockConnection, type MockConnection } from "./mockConnection";
import { activityCounts, relationsFor, turnStat, turnsOf } from "./mockDerived";
import type { MockState } from "./mockState";

const MOCK_NAMES = ["Nova", "Iris", "Atlas", "Orion", "Vega", "Lyra", "Mira", "Sage"];
const TINY_PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
const FILES_ROUTE = /^\/v1\/(?:agents\/[^/]+|runs\/[^/]+(?:\/tasks\/[^/]+)?)\/files\/(tree|content|status|search|resolve)$/;
const json = (status: number, body?: unknown): HubResponse => ({ status, body: body === undefined ? "" : JSON.stringify(body) });
// Single-agent responses and SSE carry the base Agent, without transient roster fields.
function agentData({ session_domain: _domain, team_work_id: _owner, last_activity_at: _activity,
  unusable: _unusable, unguarded: _unguarded, cursor_mcp: _cursor, delivery: _delivery, now: _now,
  ...agent }: RosterEntry): Agent {
  return agent;
}

const notFound = (what: string) => json(404, { error: { code: "not_found", message: `${what} not found` } });
const encode = (text: string) => btoa(String.fromCharCode(...new TextEncoder().encode(text)));

type DistributiveOmit<T, K extends PropertyKey> = T extends unknown ? Omit<T, K> : never;
export type Payload = DistributiveOmit<HubEvent, "seq" | "id" | "ts" | "schema">;
export type Step = { at: number; event?: Payload; act?: (s: MockState, bridge: MockBridge) => void };

export class MockBridge implements CrossAgentsBridge {
  private seq = 1000;
  private hubName?: string;
  private appliedRuns = new Set<string>();
  private events = new Set<(data: string) => void>();
  private activityClocks = new Map<string, string>();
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

  static withDiff(s: MockState, messageId: string, diff: string | undefined) {
    if (diff && turnStat(diff)) s.diffs.set(messageId, diff);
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
    const active = conversationActivityAgent(e);
    const last = active ? this.activityClocks.get(active) : undefined;
    if (active && (!last || compareInstants(e.ts, last) > 0)) this.activityClocks.set(active, e.ts);
    if (e.type === "agent.status_changed") { const a = s.agents.find((x) => x.id === e.data.id); if (a) a.status = e.data.to; }
    else if (e.type === "task.status_changed") { const t = s.runs.flatMap((d) => d.tasks).find((x) => x.id === e.data.id); if (t) { t.status = e.data.to; t.updated_at = e.ts; } }
    else if (e.type === "run.status_changed") { const r = s.runs.find((d) => d.run.id === e.data.id); if (r) { r.run.status = e.data.to; r.run.updated_at = e.ts; if (e.data.from !== e.data.to) r.run.pending_since = e.data.to === "awaiting_approval" ? e.ts : null; } }
    else if (e.type === "human.asked") s.questions.push(e.data.item);
    for (const [id, t] of s.transcripts) { const next = applyEvent(t, e); if (next !== t) s.transcripts.set(id, next); }
  }

  private agent = (key: string) => { const k = decodeURIComponent(key); return this.state.agents.find((a) => a.id === k || a.name.toLowerCase() === k.toLowerCase()); };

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

    if (method === "GET") {
      if (p === "/v1/info") return json(200, this.infoBody());
      if (p === "/v1/agents") {
        const response: ListAgentsResponse = { agents: s.agents.map((a) => {
          const work = s.works?.find((w) => w.id === a.team_work_id);
          const execution = s.executions?.[a.id];
          const policy = work && work.lead !== a.id && (work.team.includes(a.id) || (execution && execution.role !== "lead"))
            ? work.team_permission : null;
          const permission = policy == null ? permissionOf(a) : policy === "default" ? null : policy;
          const cursor_mcp: CursorMcpStatus | undefined = (a.driver ?? driverOf(a.plugin)) === "cursor-native"
            ? (permission === "bypass" ? "acp_eligible" : permission === null ? "explicit_bypass_required" : "controlled")
            : undefined;
          const transcript = s.transcripts.get(a.id);
          const activity = [...(transcript?.messages.map(m => m.accepted_at) ?? []), ...turnsOf(transcript).flatMap(t => [t.started_at, t.last_output_at, t.completed_at])];
          const last_activity_at = [...activity, a.last_activity_at, this.activityClocks.get(a.id)]
            .filter((ts): ts is string => !!ts).sort(compareInstants).at(-1) ?? null;
          const config = policy == null ? a.config : configWithPermission(a.config, permission);
          return { ...a, config, now: relationsFor(s, a).now, cursor_mcp, delivery: transcript?.delivery ?? a.delivery, last_activity_at };
        }) };
        return json(200, response);
      }
      if ((m = p.match(/^\/v1\/agents\/([^/]+)$/))) { const a = this.agent(m[1]); return a ? json(200, agentData(a)) : notFound("agent"); }
      if ((m = p.match(/^\/v1\/agents\/([^/]+)\/commands$/))) { const a = this.agent(m[1]); return a ? json(200, s.agentCommands?.[a.id] ?? { commands: [], known: false, note: "这个驱动不报告自带指令" }) : notFound("agent"); }
      if ((m = p.match(/^\/v1\/agents\/([^/]+)\/execution$/))) { const a = this.agent(m[1]); return a ? json(200, { execution: s.executions?.[a.id] ?? null }) : notFound("agent"); }
      if ((m = p.match(/^\/v1\/agents\/([^/]+)\/resume-command$/))) { const a = this.agent(m[1]); return a ? json(200, s.resume?.[a.id] ?? { command: `claude --resume 5e55${a.id.slice(4)}`, unavailable: null, shell: "bash", cwd: a.cwd, session_id: `5e55${a.id.slice(4)}`, env: [], notes: [] }) : notFound("agent"); }
      if ((m = p.match(/^\/v1\/agents\/([^/]+)\/transcript$/))) {
        const a = this.agent(m[1]);
        if (!a) return notFound("agent");
        const base: Transcript = s.transcripts.get(a.id) ?? { agent: agentData(a), driver: driverOf(a.plugin), capabilities: capabilitiesOf(a.plugin), delivery: { state: "idle", queued: 0 }, entries: [], messages: [], pending: [], active_turn: null, early_steer_reads: [], usage: null, team: [], last_seq: 0 };
        const work = (s.works ?? []).find((w) => w.lead === a.id);
        const before = url.searchParams.get("before");
        const limit = url.searchParams.get("limit");
        const eligible = before === null ? base.entries : base.entries.filter((entry) => entry.seq < Number(before));
        const entries = limit === null ? eligible : eligible.slice(Math.max(0, eligible.length - Number(limit)));
        const active = base.entries.find((entry): entry is Extract<TimelineEntry, { kind: "turn" }> => entry.kind === "turn" && !entry.completed_at && !entries.some((row) => row.seq === entry.seq));
        let active_turn: Transcript["active_turn"] = null;
        if (active) {
          const { kind, ...turn } = active;
          active_turn = turn;
        }
        const referenced = new Set([...base.pending, ...entries.flatMap((entry) => entry.kind === "receipt" || entry.kind === "turn" ? [entry.message_id] : []), ...(active_turn ? [active_turn.message_id] : [])]);
        return json(200, { ...base, entries, active_turn, messages: base.messages.filter((receipt) => referenced.has(receipt.message_id)),
          total_entries: base.entries.length, has_more: eligible.length > entries.length, agent: agentData(a), work_id: work?.id, team: work?.team ?? [], last_seq: this.seq });
      }
      if ((m = p.match(/^\/v1\/agents\/([^/]+)\/turns\/([^/]+)\/diff$/))) {
        const a = this.agent(m[1]); const mid = decodeURIComponent(m[2]);
        const turn = a && turnsOf(s.transcripts.get(a.id)).find((t) => t.message_id === mid);
        const diff = s.diffs.get(mid);
        return turn?.diff && diff ? json(200, { message_id: mid, diff, stat: turn.diff }) : notFound("turn diff");
      }
      if ((m = p.match(/^\/v1\/agents\/[^/]+\/files\/image$/))) return json(200, { path: url.searchParams.get("path") ?? "", mime: "image/png", size: 68, data: TINY_PNG });
      if ((m = p.match(/^\/v1\/agents\/[^/]+\/files\/media$/))) return json(200, { path: url.searchParams.get("path") ?? "", name: "file", mime: "text/plain", kind: "text", size: 0, offset: 0, data: "", eof: true });
      if ((m = p.match(/^\/v1\/agents\/[^/]+\/attachments\/([^/]+)$/))) { const f = s.files.get(decodeURIComponent(m[1])); return f ? json(200, { id: m[1], mime: f.mime, size: Math.floor((f.data.length * 3) / 4), data: f.data, offset: 0, eof: true }) : notFound("attachment"); }
      if ((m = p.match(/^\/v1\/runs\/([^/]+)$/))) { const d = s.runs.find((x) => x.run.id === m![1]); return d ? json(200, d) : notFound("run"); }
      if ((m = p.match(/^\/v1\/runs\/([^/]+)\/diff$/))) { const d = s.runs.find((x) => x.run.id === m![1]); return d ? json(200, { base: d.run.base_branch, head: d.run.branch, diff: s.runDiffs.get(d.run.id) ?? "", truncated: false }) : notFound("run"); }
      if ((m = p.match(/^\/v1\/runs\/([^/]+)\/integration$/))) return json(200, { outcome: "ok", snapshot: "base", integration: "worker", applied: this.appliedRuns.has(m[1]) ? "worker" : null });
      if ((m = p.match(/^\/v1\/(runs|agents)\/([^/]+)\/graph$/))) {
        const id = m[1] === "runs" ? s.runs.find((x) => x.run.id === m![2])?.run.id : this.agent(m[2])?.id;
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
      if (p === "/v1/agents" || p === "/v1/team-agents") {
        const req = body as CreateAgentRequest;
        const name = req.name || MOCK_NAMES.find((n) => !s.agents.some((a) => a.name.toLowerCase() === n.toLowerCase())) || `Nova ${s.agents.length}`;
        const id = uid(); const cwd = req.cwd || `/Users/dev/.crossagents/chats/${id}`;
        const now = new Date().toISOString();
        const created: Agent = { id, ...req, name, name_source: req.name ? "chosen" : "generated", topic: req.topic ?? null, archived_at: null, home: cwd, cwd, status: "stopped", created_at: now, updated_at: now };
        s.agents.push({
          ...created, session_domain: p === "/v1/team-agents" ? "team" : "solo",
          team_work_id: null, last_activity_at: null, unguarded: false,
          delivery: { state: "idle", queued: 0 }, now: null,
        });
        s.transcripts.set(id, transcript(created, [], 0)); this.emit({ type: "agent.created", data: { agent: created } });
        return json(201, created);
      }
      if ((m = p.match(/^\/v1\/agents\/([^/]+)\/messages$/))) return this.send(m[1], body as SendMessageRequest);
      if ((m = p.match(/^\/v1\/agents\/([^/]+)\/messages\/([^/]+)\/send-now$/))) {
        const a = this.agent(m[1]); const t = a && s.transcripts.get(a.id); const message_id = decodeURIComponent(m[2]);
        if (!a || !t?.pending.includes(message_id)) return notFound("message");
        this.announceDelivery(a.id, t.delivery.state, [message_id, ...t.pending.filter((id) => id !== message_id)]);
        this.interruptAndStart(a.id);
        return json(202, { message_id, queued: true, steered: false });
      }
      if ((m = p.match(/^\/v1\/agents\/([^/]+)\/name$/))) { const a = this.agent(m[1]); if (!a) return notFound("agent"); a.name = (body as { name: string }).name.trim(); a.name_source = "chosen"; const updated = agentData(a); this.emit({ type: "agent.updated", data: { agent: updated } }); return json(200, updated); }
      if ((m = p.match(/^\/v1\/agents\/([^/]+)\/topic$/))) { const a = this.agent(m[1]); if (!a) return notFound("agent"); a.topic = (body as { topic: string | null }).topic; const updated = agentData(a); this.emit({ type: "agent.updated", data: { agent: updated } }); return json(200, updated); }
      if ((m = p.match(/^\/v1\/agents\/([^/]+)\/model$/))) { const a = this.agent(m[1]); if (!a) return notFound("agent"); const req = body as { model: string | null; effort?: string }; a.model = req.model; if (req.effort !== undefined) a.config = { ...((a.config as Record<string, unknown>) ?? {}), ...(req.effort ? { effort: req.effort } : {}) } as Agent["config"]; const updated = agentData(a); this.emit({ type: "agent.updated", data: { agent: updated } }); return json(200, updated); }
      if ((m = p.match(/^\/v1\/agents\/([^/]+)\/settings$/))) { const a = this.agent(m[1]); if (!a) return notFound("agent"); const req = body as AgentSettingsRequest; a.config = { ...((a.config as Record<string, unknown>) ?? {}), setting_sources: req.setting_sources } as Agent["config"]; const updated = agentData(a); this.emit({ type: "agent.updated", data: { agent: updated } }); return json(200, updated); }
      if ((m = p.match(/^\/v1\/agents\/([^/]+)\/archive$/))) { const a = this.agent(m[1]); if (!a) return notFound("agent"); a.archived_at = (body as { archived: boolean }).archived ? new Date().toISOString() : null; const updated = agentData(a); this.emit({ type: "agent.updated", data: { agent: updated } }); return json(200, updated); }
      if ((m = p.match(/^\/v1\/agents\/([^/]+)\/compact$/))) return this.compact(m[1]);
      if ((m = p.match(/^\/v1\/agents\/([^/]+)\/cancel$/))) { const a = this.agent(m[1]); const live = a && turnsOf(s.transcripts.get(a.id)).find((x) => x.started_at && !x.completed_at); if (!a || !live) return json(409, { error: { code: "conflict", message: "not running" } }); this.emit({ type: "agent.turn_completed", data: { id: a.id, message_id: live.message_id, stop_reason: "cancelled" } }); this.emit({ type: "agent.status_changed", data: { id: a.id, from: "running", to: "idle" } }); this.startNext(a.id); return json(204); }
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
      if ((m = p.match(/^\/v1\/agents\/([^/]+)\/messages\/([^/]+)$/))) {
        const a = this.agent(m[1]); const t = a && s.transcripts.get(a.id); const message_id = decodeURIComponent(m[2]);
        if (!a || !t?.pending.includes(message_id)) return notFound("message");
        this.emit({ type: "agent.input_withdrawn", data: { id: a.id, message_id } });
        this.announceDelivery(a.id, t.delivery.state, t.pending.filter((id) => id !== message_id));
        return json(204);
      }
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

  private compact(key: string): HubResponse {
    const a = this.agent(key); if (!a) return notFound("agent");
    const t = this.state.transcripts.get(a.id); if (!t?.usage) return json(204);
    const used = Math.round(t.usage.size * 0.08);
    t.usage = { ...t.usage, used, parts: a.plugin === "claude" ? contextParts(used, t.usage.size) : t.usage.parts };
    this.emit({ type: "agent.usage", data: { id: a.id, used, size: t.usage.size, cost_usd: t.usage.cost_usd, tokens: t.usage.tokens } });
    return json(204);
  }

  private announceDelivery(id: string, state: DeliveryStatus["state"], pending: string[]) {
    this.emit({ type: "agent.delivery_changed", data: { id, delivery: { state, queued: pending.length }, pending } });
  }

  private interruptAndStart(id: string) {
    const running = turnsOf(this.state.transcripts.get(id)).find((turn) => !turn.completed_at);
    if (running) {
      this.emit({ type: "agent.turn_completed", data: { id, message_id: running.message_id, stop_reason: "cancelled" } });
      this.emit({ type: "agent.status_changed", data: { id, from: "running", to: "idle" } });
    }
    this.startNext(id);
  }

  private startNext(id: string) {
    const t = this.state.transcripts.get(id);
    if (!t) return;
    const [message_id, ...pending] = t.pending;
    if (!message_id) { this.announceDelivery(id, "idle", []); return; }
    const receipt = t.messages.find((m) => m.message_id === message_id);
    if (!receipt) return;
    this.emit({ type: "agent.status_changed", data: { id, from: t.agent.status, to: "running" } });
    this.emit({ type: "agent.turn_started", data: { id, message_id } });
    this.announceDelivery(id, "turn", pending);
    this.timers.push(setTimeout(() => {
      if (!turnsOf(this.state.transcripts.get(id)).some((turn) => turn.message_id === message_id && !turn.completed_at)) return;
      this.emit({ type: "agent.output", data: { id, stream: "text", text: `（mock）收到：「${receipt.input.slice(0, 40)}」。` } });
      this.emit({ type: "agent.turn_completed", data: { id, message_id, stop_reason: "end_turn" } });
      this.emit({ type: "agent.status_changed", data: { id, from: "running", to: "idle" } });
      this.startNext(id);
    }, 600));
  }

  private send(key: string, req: SendMessageRequest): HubResponse {
    const a = this.agent(key); if (!a) return notFound("agent");
    const t = this.state.transcripts.get(a.id) ?? transcript(agentData(a), [], 0);
    this.state.transcripts.set(a.id, t);
    const message_id = req.client_message_id ?? uid();
    const existing = t.messages.find((receipt) => receipt.message_id === message_id);
    if (existing) return json(202, { message_id, queued: t.pending.includes(message_id), steered: false, queued_reason: existing.queued_reason });
    const previousSteer = turnsOf(t).some((turn) => turn.items.some((item) => item.type === "steer" && item.message_id === message_id));
    if (previousSteer) return json(202, { message_id, queued: false, steered: true });
    const active = turnsOf(t).find((turn) => !turn.completed_at);
    if (req.steer && active && t.capabilities?.steer) {
      this.emit({ type: "agent.steered", data: { id: a.id, message_id, parent_message_id: active.message_id, text: req.text, from: { kind: "human" } } });
      this.emit({ type: "agent.steer_read", data: { id: a.id, message_id } });
      return json(202, { message_id, queued: false, steered: true });
    }
    const busy = t.delivery.state !== "idle";
    const queued_reason = busy ? "turn_running" : undefined;
    this.emit({ type: "agent.input", data: { id: a.id, message_id, text: req.text, queued: busy, from: { kind: "human" }, queued_reason } });
    this.announceDelivery(a.id, busy ? t.delivery.state : "starting", req.now ? [message_id, ...t.pending] : [...t.pending, message_id]);
    if (!busy) this.startNext(a.id);
    else if (req.now) this.interruptAndStart(a.id);
    return json(202, { message_id, queued: busy, steered: false, queued_reason });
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
