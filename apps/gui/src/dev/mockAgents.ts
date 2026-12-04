// Agent routes and the in-memory conversation state machine for the mock hub.
import type { Agent } from "@bindings/Agent";
import type { AgentSettingsRequest } from "@bindings/AgentSettingsRequest";
import type { CreateAgentRequest } from "@bindings/CreateAgentRequest";
import type { CursorMcpStatus } from "@bindings/CursorMcpStatus";
import type { ListAgentsResponse } from "@bindings/ListAgentsResponse";
import type { RosterEntry } from "@bindings/RosterEntry";
import type { SendMessageRequest } from "@bindings/SendMessageRequest";
import type { DeliveryStatus } from "@bindings/DeliveryStatus";
import type { Transcript } from "@bindings/Transcript";
import type { TimelineEntry } from "@bindings/TimelineEntry";
import type { HubResponse } from "../bridge";
import { conversationActivityAgent, type HubEvent } from "../hubEvents";
import { compareInstants } from "../lib/listTime";
import { configWithPermission, permissionOf } from "../lib/permission";
import { applyEvent, turnsOf } from "../lib/transcriptFold";
import { capabilitiesOf, driverOf, uid } from "./fixtures";
import { contextParts, transcript } from "./transcriptFixtures";
import { relationsFor } from "./mockDerived";
import { json, notFound } from "./mockResponse";
import type { MockState, Payload } from "./mockState";

const MOCK_NAMES = ["Nova", "Iris", "Atlas", "Orion", "Vega", "Lyra", "Mira", "Sage"];

// Single-agent responses and SSE carry the base Agent, without transient roster fields.
function agentData({ session_domain: _domain, team_work_id: _owner, last_activity_at: _activity,
  unusable: _unusable, unguarded: _unguarded, cursor_mcp: _cursor, delivery: _delivery, now: _now,
  ...agent }: RosterEntry): Agent {
  return agent;
}

export class MockAgents {
  private activityClocks = new Map<string, string>();

  constructor(
    private state: MockState,
    private emit: (payload: Payload) => void,
    private sequence: () => number,
    private schedule: (act: () => void, delay: number) => void,
  ) {}

  observe(e: HubEvent) {
    const s = this.state;
    const active = conversationActivityAgent(e);
    const last = active ? this.activityClocks.get(active) : undefined;
    if (active && (!last || compareInstants(e.ts, last) > 0)) this.activityClocks.set(active, e.ts);
    if (e.type === "agent.status_changed") { const a = s.agents.find((x) => x.id === e.data.id); if (a) a.status = e.data.to; }
    for (const [id, t] of s.transcripts) { const next = applyEvent(t, e); if (next !== t) s.transcripts.set(id, next); }
  }

  agentId(key: string) {
    return this.find(key)?.id;
  }

  private find(key: string) {
    const k = decodeURIComponent(key);
    return this.state.agents.find((a) => a.id === k || a.name.toLowerCase() === k.toLowerCase());
  }

  route(method: string, url: URL, body: unknown): HubResponse | undefined {
    const s = this.state;
    const p = url.pathname;
    let m: RegExpMatchArray | null;
    if (method === "GET") {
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
      if ((m = p.match(/^\/v1\/agents\/([^/]+)$/))) { const a = this.find(m[1]); return a ? json(200, agentData(a)) : notFound("agent"); }
      if ((m = p.match(/^\/v1\/agents\/([^/]+)\/commands$/))) { const a = this.find(m[1]); return a ? json(200, s.agentCommands?.[a.id] ?? { commands: [], known: false, note: "这个驱动不报告自带指令" }) : notFound("agent"); }
      if ((m = p.match(/^\/v1\/agents\/([^/]+)\/execution$/))) { const a = this.find(m[1]); return a ? json(200, { execution: s.executions?.[a.id] ?? null }) : notFound("agent"); }
      if ((m = p.match(/^\/v1\/agents\/([^/]+)\/resume-command$/))) { const a = this.find(m[1]); return a ? json(200, s.resume?.[a.id] ?? { command: `claude --resume 5e55${a.id.slice(4)}`, unavailable: null, shell: "bash", cwd: a.cwd, session_id: `5e55${a.id.slice(4)}`, env: [], notes: [] }) : notFound("agent"); }
      if ((m = p.match(/^\/v1\/agents\/([^/]+)\/transcript$/))) {
        const a = this.find(m[1]);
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
          total_entries: base.entries.length, has_more: eligible.length > entries.length, agent: agentData(a), work_id: work?.id, team: work?.team ?? [], last_seq: this.sequence() });
      }
      if ((m = p.match(/^\/v1\/agents\/([^/]+)\/turns\/([^/]+)\/diff$/))) {
        const a = this.find(m[1]); const mid = decodeURIComponent(m[2]);
        const turn = a && turnsOf(s.transcripts.get(a.id)).find((t) => t.message_id === mid);
        const diff = s.diffs.get(mid);
        return turn?.diff && diff ? json(200, { message_id: mid, diff, stat: turn.diff }) : notFound("turn diff");
      }
    }
    if (method === "POST") {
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
        const a = this.find(m[1]); const t = a && s.transcripts.get(a.id); const message_id = decodeURIComponent(m[2]);
        if (!a || !t?.pending.includes(message_id)) return notFound("message");
        this.announceDelivery(a.id, t.delivery.state, [message_id, ...t.pending.filter((id) => id !== message_id)]);
        this.interruptAndStart(a.id);
        return json(202, { message_id, queued: true, steered: false });
      }
      if ((m = p.match(/^\/v1\/agents\/([^/]+)\/name$/))) { const a = this.find(m[1]); if (!a) return notFound("agent"); a.name = (body as { name: string }).name.trim(); a.name_source = "chosen"; const updated = agentData(a); this.emit({ type: "agent.updated", data: { agent: updated } }); return json(200, updated); }
      if ((m = p.match(/^\/v1\/agents\/([^/]+)\/topic$/))) { const a = this.find(m[1]); if (!a) return notFound("agent"); a.topic = (body as { topic: string | null }).topic; const updated = agentData(a); this.emit({ type: "agent.updated", data: { agent: updated } }); return json(200, updated); }
      if ((m = p.match(/^\/v1\/agents\/([^/]+)\/model$/))) { const a = this.find(m[1]); if (!a) return notFound("agent"); const req = body as { model: string | null; effort?: string }; a.model = req.model; if (req.effort !== undefined) a.config = { ...((a.config as Record<string, unknown>) ?? {}), ...(req.effort ? { effort: req.effort } : {}) } as Agent["config"]; const updated = agentData(a); this.emit({ type: "agent.updated", data: { agent: updated } }); return json(200, updated); }
      if ((m = p.match(/^\/v1\/agents\/([^/]+)\/settings$/))) { const a = this.find(m[1]); if (!a) return notFound("agent"); const req = body as AgentSettingsRequest; a.config = { ...((a.config as Record<string, unknown>) ?? {}), setting_sources: req.setting_sources } as Agent["config"]; const updated = agentData(a); this.emit({ type: "agent.updated", data: { agent: updated } }); return json(200, updated); }
      if ((m = p.match(/^\/v1\/agents\/([^/]+)\/archive$/))) { const a = this.find(m[1]); if (!a) return notFound("agent"); a.archived_at = (body as { archived: boolean }).archived ? new Date().toISOString() : null; const updated = agentData(a); this.emit({ type: "agent.updated", data: { agent: updated } }); return json(200, updated); }
      if ((m = p.match(/^\/v1\/agents\/([^/]+)\/compact$/))) return this.compact(m[1]);
      if ((m = p.match(/^\/v1\/agents\/([^/]+)\/cancel$/))) { const a = this.find(m[1]); const live = a && turnsOf(s.transcripts.get(a.id)).find((x) => x.started_at && !x.completed_at); if (!a || !live) return json(409, { error: { code: "conflict", message: "not running" } }); this.emit({ type: "agent.turn_completed", data: { id: a.id, message_id: live.message_id, stop_reason: "cancelled" } }); this.emit({ type: "agent.status_changed", data: { id: a.id, from: "running", to: "idle" } }); this.startNext(a.id); return json(204); }
    }
    if (method === "DELETE") {
      if ((m = p.match(/^\/v1\/agents\/([^/]+)\/messages\/([^/]+)$/))) {
        const a = this.find(m[1]); const t = a && s.transcripts.get(a.id); const message_id = decodeURIComponent(m[2]);
        if (!a || !t?.pending.includes(message_id)) return notFound("message");
        this.emit({ type: "agent.input_withdrawn", data: { id: a.id, message_id } });
        this.announceDelivery(a.id, t.delivery.state, t.pending.filter((id) => id !== message_id));
        return json(204);
      }
    }
    return undefined;
  }

  private compact(key: string): HubResponse {
    const a = this.find(key); if (!a) return notFound("agent");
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
    this.schedule(() => {
      if (!turnsOf(this.state.transcripts.get(id)).some((turn) => turn.message_id === message_id && !turn.completed_at)) return;
      this.emit({ type: "agent.output", data: { id, stream: "text", text: `（mock）收到：「${receipt.input.slice(0, 40)}」。` } });
      this.emit({ type: "agent.turn_completed", data: { id, message_id, stop_reason: "end_turn" } });
      this.emit({ type: "agent.status_changed", data: { id, from: "running", to: "idle" } });
      this.startNext(id);
    }, 600);
  }

  private send(key: string, req: SendMessageRequest): HubResponse {
    const a = this.find(key); if (!a) return notFound("agent");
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
}
