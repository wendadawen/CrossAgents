// Pure, deterministic transcript event reducer mirroring `crates/hub/src/runtime/transcript.rs`.
// Kept React-free so adversarial sync and timeline tests run directly under `node --test`.

import type { AgentExit } from "@bindings/AgentExit";
import type { Event as HubEvent } from "@bindings/Event";
import type { TimelineEntry } from "@bindings/TimelineEntry";
import type { Transcript } from "@bindings/Transcript";
import type { TranscriptItem } from "@bindings/TranscriptItem";
import type { TranscriptTurn } from "@bindings/TranscriptTurn";
import { turnStat } from "./diff.ts";
import { mergeUsage } from "./mergeUsage.ts";

type ToolCall = Extract<TranscriptItem, { type: "tool_call" }>;
type TurnEntry = Extract<TimelineEntry, { kind: "turn" }>;
type Carry = (n: Transcript) => Transcript;

export type FoldResult = { transcript: Transcript; gap: boolean };

const pendingExits = new WeakMap<Transcript, { exit: AgentExit; message: string }>();

export function turnsOf(t: { entries: readonly TimelineEntry[] } | undefined): TranscriptTurn[] {
  if (!t) return [];
  return t.entries.filter((e): e is TurnEntry => e.kind === "turn");
}

export function entryKey(entry: TimelineEntry): string {
  return entry.kind === "turn" ? entry.message_id : entry.id;
}

export function entryAt(entry: TimelineEntry): string {
  return entry.kind === "turn" ? entry.sent_at : entry.at;
}

export function latestErrorOf(
  t: { entries: readonly TimelineEntry[] } | undefined,
): { message: string; exit?: AgentExit } | undefined {
  if (!t) return undefined;
  for (let i = t.entries.length - 1; i >= 0; i--) {
    const entry = t.entries[i];
    if (entry.kind === "notice" && entry.level === "error") return { message: entry.message, exit: entry.exit };
  }
  return undefined;
}

export function eventBelongsToAgent(event: HubEvent, agentId: string, workId?: string): boolean {
  if (event.type === "agent.updated") return event.data.agent.id === agentId;
  if (event.type === "work.updated") return Boolean(workId && event.data.work.id === workId);
  if (event.type.startsWith("agent.") && "data" in event && "id" in event.data) return event.data.id === agentId;
  return false;
}

/** Folds one event into `t`, reporting `gap: true` instead of silently dropping orphan deltas. */
export function applyTranscriptEvent(t: Transcript, event: HubEvent): FoldResult {
  const seq = event.seq;
  if (!eventBelongsToAgent(event, t.agent.id, t.work_id)) return { transcript: t, gap: false };

  const carryExit: Carry = (next) => {
    const pe = pendingExits.get(t);
    if (pe) pendingExits.set(next, pe);
    return next;
  };
  const ok = (next: Transcript): FoldResult => ({ transcript: carryExit(next), gap: false });
  const pushNotice = (
    level: "info" | "warning" | "error",
    message: string,
    exit?: AgentExit,
    clearExit = false,
  ): FoldResult => {
    const entry: TimelineEntry = { kind: "notice", id: `notice-${seq}`, seq, at: event.ts, level, message, ...(exit ? { exit } : {}) };
    const next: Transcript = { ...t, entries: [...t.entries, entry], last_seq: seq };
    return { transcript: clearExit ? next : carryExit(next), gap: false };
  };

  switch (event.type) {
    case "agent.updated":
      return ok({ ...t, agent: { ...event.data.agent, status: t.agent.status }, last_seq: seq });
    case "agent.model_changed": {
      const { model, effort, from_model, from_effort } = event.data;
      const entry: TimelineEntry = { kind: "model_switch", id: `switch-${seq}`, seq, at: event.ts, model, effort, from_model, from_effort };
      return ok({ ...t, entries: [...t.entries, entry], last_seq: seq });
    }
    case "agent.segment_started": {
      const { run_id, task_id, key, title, role, session_id } = event.data;
      const entry: TimelineEntry = {
        kind: "segment_started",
        id: `segment-start-${seq}`,
        seq,
        at: event.ts,
        run_id,
        task_id,
        key,
        title,
        role,
        ...(session_id ? { session_id } : {}),
      };
      return ok({ ...t, entries: [...t.entries, entry], last_seq: seq });
    }
    case "agent.segment_ended": {
      const { run_id, task_id, key, title, role, status, session_id } = event.data;
      const entry: TimelineEntry = {
        kind: "segment_ended",
        id: `segment-end-${seq}`,
        seq,
        at: event.ts,
        run_id,
        task_id,
        key,
        title,
        role,
        status,
        ...(session_id ? { session_id } : {}),
      };
      return ok({ ...t, entries: [...t.entries, entry], last_seq: seq });
    }
    case "agent.status_changed":
      return ok({ ...t, agent: { ...t.agent, status: event.data.to }, last_seq: seq });
    case "agent.delivery_changed":
      return ok({ ...t, delivery: event.data.delivery, last_seq: seq });
    case "agent.input": {
      if (findTurnIndex(t.entries, event.data.message_id) >= 0) return ok({ ...t, last_seq: seq });
      const turn: TurnEntry = {
        kind: "turn", seq, message_id: event.data.message_id, input: event.data.text, from: event.data.from ?? null,
        reply_to: event.data.reply_to, thread: event.data.thread, reply_excerpt: event.data.reply_excerpt,
        sent_at: event.ts, started_at: null, completed_at: null, stop_reason: null, items: [],
        ...(event.data.attachments?.length ? { attachments: event.data.attachments } : {}),
        ...(event.data.notices?.length ? { notices: event.data.notices } : {}),
        ...(event.data.queued_reason ? { queued_reason: event.data.queued_reason } : {}),
      };
      return ok({ ...t, entries: [...t.entries, turn], last_seq: seq });
    }
    case "agent.input_updated":
      return withTurn(t, seq, event.data.message_id, (x) => (x.started_at ? x : { ...x, input: event.data.text }), carryExit);
    case "agent.input_withdrawn":
      return withTurn(t, seq, event.data.message_id, (x) => (x.started_at ? x : { ...x, withdrawn: true }), carryExit);
    case "agent.steered": {
      const { message_id, text, attachments } = event.data;
      const item: TranscriptItem = { type: "steer", message_id, text, read: false, ...(attachments?.length ? { attachments } : {}) };
      return withActiveTurn(t, seq, (items) => [...items, item], {}, carryExit);
    }
    case "agent.steer_read": {
      const mid = event.data.message_id;
      return withMatchingItem(t, seq, (x) => x.type === "steer" && x.message_id === mid && !x.read, (x) => ({ ...x, read: true }) as TranscriptItem, carryExit);
    }
    case "agent.turn_started":
      return withTurn(t, seq, event.data.message_id, (x) => ({ ...x, started_at: event.ts, last_output_at: advanceOutputAt(x.last_output_at, event.ts) }), carryExit);
    case "agent.turn_completed":
      return withTurn(t, seq, event.data.message_id, (x) => ({ ...x, completed_at: event.ts, stop_reason: event.data.stop_reason }), carryExit);
    case "agent.output": {
      const { stream, text } = event.data;
      return withActiveTurn(
        t, seq,
        (items) => {
          const last = items[items.length - 1];
          return last?.type === "output" && last.stream === stream
            ? [...items.slice(0, -1), { ...last, text: last.text + text }]
            : [...items, { type: "output", stream, text }];
        },
        { allowPending: true, outputAt: event.ts },
        carryExit,
      );
    }
    case "agent.tool_call": {
      const { tool_call_id, title, kind, status } = event.data;
      // A queued input has no tool identity yet. Prefer the last started turn
      // for delayed starts, as the Hub does, while still supporting first input.
      const allowPending = activeTurnIndex(t.entries, false) < 0;
      return withActiveTurn(t, seq, (items) => {
        const found = findToolCall(items, tool_call_id);
        if (!found) return [...items, { type: "tool_call", tool_call_id, title, kind, status }];
        if (found.item.has_detail) return undefined;
        const next = items.slice();
        next[found.index] = mergeToolCall(found.item, title, kind, status);
        return next;
      }, { allowPending, outputAt: event.ts }, carryExit);
    }
    case "agent.tool_call_updated": {
      const { tool_call_id, title, status } = event.data;
      return withToolCall(t, seq, tool_call_id, (item) => mergeToolCall(item, title, null, status), event.ts, carryExit);
    }
    case "agent.tool_output":
      return withToolCall(t, seq, event.data.tool_call_id, (item) => ({ ...item, output: (item.output ?? "") + event.data.text }), event.ts, carryExit);
    case "agent.tool_detail": {
      const update = event.data.detail;
      return withToolCall(t, seq, event.data.tool_call_id, (item) => ({
        ...item,
        title: update.command ?? item.title,
        detail: { ...item.detail, ...update, changes: update.changes.length ? update.changes : item.detail?.changes ?? [] },
      }), event.ts, carryExit);
    }
    case "agent.turn_diff": {
      const { message_id, diff, source } = event.data;
      const idx = message_id ? findTurnIndex(t.entries, message_id) : activeTurnIndex(t.entries, false);
      if (idx < 0) return { transcript: t, gap: true };
      const entries = t.entries.slice();
      entries[idx] = { ...(entries[idx] as TurnEntry), diff: turnStat(diff, source) };
      return ok({ ...t, entries, last_seq: seq });
    }
    case "agent.permission": {
      const { kind, title, decision } = event.data;
      const idx = runningTurnIndex(t.entries);
      return idx >= 0
        ? appendTurnItem(t, idx, seq, { type: "permission", kind, title, decision }, carryExit)
        : pushNotice("info", `${title} (${decision})`);
    }
    case "agent.warning": {
      const idx = runningTurnIndex(t.entries);
      return idx >= 0
        ? appendTurnItem(t, idx, seq, { type: "warning", message: event.data.message }, carryExit)
        : pushNotice("warning", event.data.message);
    }
    case "agent.compacted":
      return pushNotice("info", "上下文已压缩");
    case "agent.adopted": {
      const active = Boolean(event.data.message_id);
      const msg = active ? "hub 已重启，当前执行已由新 hub 接管并继续运行" : "hub 已重启，会话已由新 hub 接管";
      const idx = active ? runningTurnIndex(t.entries) : -1;
      return idx >= 0 ? appendTurnItem(t, idx, seq, { type: "warning", message: msg }, carryExit) : pushNotice("info", msg);
    }
    case "agent.exited": {
      const { cause, code, message } = event.data;
      const next: Transcript = { ...t, last_seq: seq };
      pendingExits.set(next, { exit: { cause, code }, message });
      return { transcript: next, gap: false };
    }
    case "agent.error": {
      const message = event.data.message;
      const pe = pendingExits.get(t);
      const exit = pe && pe.message === message ? pe.exit : undefined;
      const idx = exit ? -1 : runningTurnIndex(t.entries);
      return idx >= 0 ? appendTurnItem(t, idx, seq, { type: "error", message }, (n) => n) : pushNotice("error", message, exit, true);
    }
    case "agent.usage":
      return ok({ ...t, usage: mergeUsage(t.usage, event.data), last_seq: seq });
    case "agent.context":
      return t.usage ? ok({ ...t, usage: { ...t.usage, parts: event.data.parts }, last_seq: seq }) : ok({ ...t, last_seq: seq });
    case "work.updated":
      return ok({ ...t, team: event.data.work.team, last_seq: seq });
    default:
      return { transcript: t, gap: false };
  }
}

export function applyEvent(t: Transcript, event: HubEvent): Transcript {
  return applyTranscriptEvent(t, event).transcript;
}

function advanceOutputAt(prev: string | undefined, next: string): string {
  if (!prev) return next;
  const prevMs = Date.parse(prev);
  const nextMs = Date.parse(next);
  return Number.isFinite(prevMs) && Number.isFinite(nextMs) ? (prevMs > nextMs ? prev : next) : prev > next ? prev : next;
}

function findTurnIndex(entries: readonly TimelineEntry[], messageId: string): number {
  for (let i = entries.length - 1; i >= 0; i--) {
    const entry = entries[i];
    if (entry.kind === "turn" && entry.message_id === messageId) return i;
  }
  return -1;
}

function runningTurnIndex(entries: readonly TimelineEntry[]): number {
  for (let i = entries.length - 1; i >= 0; i--) {
    const entry = entries[i];
    if (entry.kind === "turn" && entry.started_at && !entry.completed_at) return i;
  }
  return -1;
}

function activeTurnIndex(entries: readonly TimelineEntry[], allowPending: boolean): number {
  let startedIndex = -1;
  let pendingIndex = -1;
  for (let i = entries.length - 1; i >= 0; i--) {
    const entry = entries[i];
    if (entry.kind !== "turn") continue;
    if (entry.started_at && !entry.completed_at) return i;
    if (allowPending && pendingIndex < 0 && !entry.completed_at && !entry.withdrawn) pendingIndex = i;
    if (startedIndex < 0 && entry.started_at) startedIndex = i;
  }
  return allowPending && pendingIndex >= 0 ? pendingIndex : startedIndex;
}

function appendTurnItem(t: Transcript, index: number, seq: number, item: TranscriptItem, carry: Carry): FoldResult {
  const entries = t.entries.slice();
  const target = entries[index] as TurnEntry;
  entries[index] = { ...target, items: [...target.items, item] };
  return { transcript: carry({ ...t, entries, last_seq: seq }), gap: false };
}

function withTurn(t: Transcript, seq: number, messageId: string, change: (turn: TurnEntry) => TurnEntry, carry: Carry): FoldResult {
  const i = findTurnIndex(t.entries, messageId);
  if (i < 0) return { transcript: t, gap: true };
  const entries = t.entries.slice();
  entries[i] = change(entries[i] as TurnEntry);
  return { transcript: carry({ ...t, entries, last_seq: seq }), gap: false };
}

function withActiveTurn(
  t: Transcript,
  seq: number,
  change: (items: TranscriptItem[]) => TranscriptItem[] | undefined,
  opts: { allowPending?: boolean; outputAt?: string },
  carry: Carry,
): FoldResult {
  const index = activeTurnIndex(t.entries, Boolean(opts.allowPending));
  if (index < 0) return { transcript: t, gap: true };
  const entries = t.entries.slice();
  const target = entries[index] as TurnEntry;
  const items = change(target.items);
  if (!items) return { transcript: t, gap: true };
  entries[index] = {
    ...target,
    items,
    ...(opts.outputAt
      ? { started_at: target.started_at ?? opts.outputAt, last_output_at: advanceOutputAt(target.last_output_at, opts.outputAt) }
      : {}),
  };
  return { transcript: carry({ ...t, entries, last_seq: seq }), gap: false };
}

function withToolCall(
  t: Transcript,
  seq: number,
  callId: string,
  change: (item: ToolCall) => ToolCall,
  outputAt: string | undefined,
  carry: Carry,
): FoldResult {
  for (let i = t.entries.length - 1; i >= 0; i--) {
    const entry = t.entries[i];
    if (entry.kind !== "turn") continue;
    const found = findToolCall(entry.items, callId);
    if (!found) continue;
    // Slim history omits the prefix. A full snapshot must be recovered before folding deltas.
    if (found.item.has_detail) return { transcript: t, gap: true };
    const items = entry.items.slice();
    items[found.index] = change(found.item);
    const entries = t.entries.slice();
    entries[i] = { ...entry, items, ...(outputAt ? { last_output_at: advanceOutputAt(entry.last_output_at, outputAt) } : {}) };
    return { transcript: carry({ ...t, entries, last_seq: seq }), gap: false };
  }
  return { transcript: t, gap: true };
}

function findToolCall(items: readonly TranscriptItem[], callId: string): { index: number; item: ToolCall } | undefined {
  for (const [index, item] of items.entries()) {
    if (item.type === "tool_call" && item.tool_call_id === callId) return { index, item };
  }
}

// Starts and updates describe the same call. Ignore delayed nonterminal status
// and title changes once the call has reached a later stage.
function mergeToolCall(item: ToolCall, title: string | null, kind: string | null, status: ToolCall["status"] | null): ToolCall {
  const terminal = item.status === "completed" || item.status === "failed";
  const stale = (item.status === "in_progress" && status === "pending") ||
    (terminal && (status === "pending" || status === "in_progress"));
  return {
    ...item,
    kind: kind ?? item.kind,
    title: item.detail?.command ?? (stale ? item.title : title ?? item.title),
    status: stale ? item.status : status ?? item.status,
  };
}

function withMatchingItem(
  t: Transcript,
  seq: number,
  match: (item: TranscriptItem) => boolean,
  change: (item: TranscriptItem) => TranscriptItem,
  carry: Carry,
): FoldResult {
  for (let i = t.entries.length - 1; i >= 0; i--) {
    const entry = t.entries[i];
    if (entry.kind !== "turn") continue;
    const at = entry.items.findIndex(match);
    if (at < 0) continue;
    const items = entry.items.slice();
    items[at] = change(items[at]);
    const entries = t.entries.slice();
    entries[i] = { ...entry, items };
    return { transcript: carry({ ...t, entries, last_seq: seq }), gap: false };
  }
  return { transcript: t, gap: true };
}
