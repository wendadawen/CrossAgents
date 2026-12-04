// Pure, deterministic transcript event reducer mirroring `crates/hub/src/runtime/transcript.rs`.
// Kept React-free so adversarial sync and timeline tests run directly under `node --test`.

import type { ApprovalKey } from "@bindings/ApprovalKey";
import type { ApprovalDelivery } from "@bindings/ApprovalDelivery";
import type { AgentExit } from "@bindings/AgentExit";
import type { Event as HubEvent } from "@bindings/Event";
import type { MessageReceipt } from "@bindings/MessageReceipt";
import type { TimelineEntry } from "@bindings/TimelineEntry";
import type { Transcript } from "@bindings/Transcript";
import type { TranscriptItem } from "@bindings/TranscriptItem";
import type { TranscriptTurn } from "@bindings/TranscriptTurn";
import { turnStat } from "./diff.ts";
import { mergeUsage } from "./mergeUsage.ts";

import { projectToolObservation } from "./toolcallObservation.ts";
type ApprovalEntry = Extract<TimelineEntry, { kind: "approval" }>;
type TurnEntry = Extract<TimelineEntry, { kind: "turn" }>;
type Carry = (n: Transcript) => Transcript;

export type FoldResult = { transcript: Transcript; gap: boolean };

const pendingExits = new WeakMap<Transcript, { exit: AgentExit; message: string }>();

export function turnsOf(t: Pick<Transcript, "entries" | "active_turn"> | undefined): TranscriptTurn[] {
  if (!t) return [];
  const turns: TranscriptTurn[] = t.entries.filter((e): e is TurnEntry => e.kind === "turn");
  if (t.active_turn && !turns.some((turn) => turn.message_id === t.active_turn!.message_id)) {
    return [...turns, t.active_turn].sort((a, b) => a.seq - b.seq);
  }
  return turns;
}

const receiptIndices = new WeakMap<Transcript["messages"], ReadonlyMap<string, number>>();
function receiptIndex(messages: Transcript["messages"]): ReadonlyMap<string, number> {
  let index = receiptIndices.get(messages);
  if (!index) {
    index = new Map(messages.map((message, i) => [message.message_id, i]));
    receiptIndices.set(messages, index);
  }
  return index;
}

export function receiptOf(t: Transcript, id: string): MessageReceipt | undefined {
  const index = receiptIndex(t.messages).get(id);
  return index === undefined ? undefined : t.messages[index];
}

export function pendingReceipts(t: Transcript): MessageReceipt[] {
  return t.pending.flatMap((id) => {
    const receipt = receiptOf(t, id);
    return receipt ? [receipt] : [];
  });
}

export function entryKey(entry: TimelineEntry): string {
  return String(entry.seq);
}

export function entryAt(entry: TimelineEntry): string {
  return entry.kind === "turn" ? entry.started_at : entry.at;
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

function roundStart(entries: readonly TimelineEntry[], id: string) {
  return entries.find((entry): entry is Extract<TimelineEntry, { kind: "round_started" }> => entry.kind === "round_started" && entry.run_id === id);
}

export function eventBelongsToAgent(event: HubEvent, agentId: string, workId?: string, entries: readonly TimelineEntry[] = []): boolean {
  if (event.type === "agent.updated") return event.data.agent.id === agentId;
  if (event.type === "work.updated") return Boolean(workId && event.data.work.id === workId);
  if (event.type === "run.created") return event.data.run.planner === agentId;
  if (event.type === "run.status_changed") return !!roundStart(entries, event.data.id);
  if (event.type === "task.handed_off") return event.data.handoff.from === agentId || event.data.handoff.to === agentId || !!roundStart(entries, event.data.run_id);
  if (event.type.startsWith("agent.") && "data" in event && "id" in event.data) return event.data.id === agentId;
  return false;
}

/** Folds one event into `t`, reporting `gap: true` instead of silently dropping orphan deltas. */
export function applyTranscriptEvent(t: Transcript, event: HubEvent, preserveLiveDelivery = false): FoldResult {
  if (event.seq <= t.last_seq) return { transcript: t, gap: false };
  // Fold the supplemental turn at its original anchor without moving the page cursor.
  const active = t.active_turn;
  if (active && !t.entries.some((entry) => entry.seq === active.seq)) {
    const expanded = { ...t, entries: [...t.entries, { kind: "turn" as const, ...active }].sort((a, b) => a.seq - b.seq), active_turn: null };
    const exit = pendingExits.get(t);
    if (exit) pendingExits.set(expanded, exit);
    const result = fold(expanded, event, preserveLiveDelivery);
    if (result.transcript === expanded) return { ...result, transcript: t };
    const updated = result.transcript.entries.find((entry): entry is TurnEntry => entry.seq === active.seq && entry.kind === "turn");
    // Completion removes active_turn from a GET. Recover the execution in history so that
    // late output cannot be applied to another turn and the page cursor never skips entries.
    if (updated?.completed_at && t.has_more) return { transcript: t, gap: true };
    const next = { ...result.transcript, active_turn: updated && !updated.completed_at ? execution(updated) : null, entries: result.transcript.entries.filter((entry) => entry.seq !== active.seq) };
    const pendingExit = pendingExits.get(result.transcript);
    if (pendingExit) pendingExits.set(next, pendingExit);
    return { ...result, transcript: next };
  }
  return fold(t, event, preserveLiveDelivery);
}

function execution({ kind, ...turn }: TurnEntry): TranscriptTurn { return turn; }

export function sameApprovalKey(a: ApprovalKey, b: ApprovalKey): boolean {
  return a.agent_id === b.agent_id && a.session_instance_id === b.session_instance_id &&
    a.message_id === b.message_id && a.request_id === b.request_id;
}

function acceptsDelivery(previous: ApprovalDelivery | null, next: ApprovalDelivery): boolean {
  if (!previous) return true;
  if (previous.action !== next.action) return false;
  switch (previous.evidence.kind) {
    case "queued": return true;
    case "unknown": return ["write_failed", "written", "acknowledged"].includes(next.evidence.kind);
    case "written": return next.evidence.kind === "acknowledged";
    default: return false;
  }
}

/** Match the Hub receipt merge: the first event owns the anchor and neither observation
 * authorizes execution. An unknown resolution may be refined by confirmed owner evidence. */
function foldApproval(previous: ApprovalEntry | undefined, event: Extract<HubEvent, { type: "agent.approval_resolved" | "agent.approval_delivered" }>): ApprovalEntry {
  const entry: ApprovalEntry = previous ?? {
    kind: "approval", seq: event.seq, at: event.ts, request_kind: "", title: "",
    receipt: { key: event.data.key, resolution: null, delivery: null }, link: null,
  };
  const next = { ...entry, receipt: { ...entry.receipt }, link: entry.link ?? event.data.link };
  if (event.type === "agent.approval_resolved") {
    if (!next.request_kind) {
      next.request_kind = event.data.kind;
      next.title = event.data.title;
    }
    if (!next.receipt.resolution || (next.receipt.resolution.kind === "unknown" && event.data.resolution.kind !== "unknown")) {
      next.receipt.resolution = event.data.resolution;
    }
  } else {
    next.receipt.resolution ??= { kind: "unknown", reason: "resolution_lost" };
    if (acceptsDelivery(next.receipt.delivery, event.data.delivery)) next.receipt.delivery = event.data.delivery;
  }
  return next;
}

function fold(t: Transcript, event: HubEvent, preserveLiveDelivery: boolean): FoldResult {
  const seq = event.seq;
  if (!eventBelongsToAgent(event, t.agent.id, t.work_id, t.entries)) return { transcript: t, gap: false };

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
    case "run.created": {
      const { run } = event.data;
      if (roundStart(t.entries, run.id)) return ok({ ...t, last_seq: seq });
      const entry: TimelineEntry = { kind: "round_started", id: `round-start-${seq}`, seq, at: event.ts, run_id: run.id, title: run.title, round: 1, ...(run.work_id ? { work_id: run.work_id } : {}) };
      return ok({ ...t, entries: [...t.entries, entry], last_seq: seq });
    }
    case "run.status_changed": {
      const { id, to, note } = event.data;
      const start = roundStart(t.entries, id);
      if (!start || !["completed", "failed", "cancelled"].includes(to) || t.entries.some((entry) => entry.kind === "round_ended" && entry.run_id === id)) return ok({ ...t, last_seq: seq });
      const entry: TimelineEntry = { kind: "round_ended", id: `round-end-${seq}`, seq, at: event.ts, run_id: id, title: start.title, round: start.round, status: to, ...(start.work_id ? { work_id: start.work_id } : {}), ...(note ? { note } : {}) };
      return ok({ ...t, entries: [...t.entries, entry], last_seq: seq });
    }
    case "task.handed_off": {
      const { run_id, handoff } = event.data;
      const entry: TimelineEntry = { kind: "handoff", id: `handoff-${seq}`, seq, at: event.ts, run_id, handoff };
      return ok({ ...t, entries: [...t.entries, entry], last_seq: seq });
    }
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
    case "agent.delivery_changed": {
      if (preserveLiveDelivery) return ok({ ...t, last_seq: seq });
      const { delivery, pending } = event.data;
      // Historical events do not contain the inbox order. Only a fresh snapshot can supply it.
      if (!pending || delivery.queued !== pending.length || pending.some((id) => !receiptOf(t, id))) return { transcript: t, gap: true };
      return ok({ ...t, delivery, pending, last_seq: seq });
    }
    case "agent.input": {
      if (receiptOf(t, event.data.message_id)) return ok({ ...t, last_seq: seq });
      const { message_id, text, from, reply_to, thread, reply_excerpt, attachments, notices, queued_reason } = event.data;
      const receipt: MessageReceipt = {
        accepted_seq: seq, accepted_at: event.ts, execution_seq: null, message_id, input: text, from: from ?? null,
        reply_to, thread, reply_excerpt,
        ...(attachments?.length ? { attachments } : {}), ...(notices?.length ? { notices } : {}),
        ...(queued_reason ? { queued_reason } : {}),
      };
      return ok({ ...t, messages: [...t.messages, receipt], entries: [...t.entries, { kind: "receipt", seq, at: event.ts, message_id }], last_seq: seq });
    }
    case "agent.input_refused": {
      const { message_id, text, from, reason } = event.data;
      return ok({ ...t, entries: [...t.entries, { kind: "input_refused", seq, at: event.ts, message_id, text, from: from ?? null, reason }], last_seq: seq });
    }
    case "agent.input_updated":
    case "agent.input_withdrawn": {
      const index = receiptIndex(t.messages).get(event.data.message_id);
      if (index === undefined) return t.has_more ? { transcript: t, gap: true } : ok({ ...t, last_seq: seq });
      const receipt = t.messages[index];
      if (receipt.execution_seq !== null) return ok({ ...t, last_seq: seq });
      const messages = t.messages.slice();
      messages[index] = event.type === "agent.input_updated" ? { ...receipt, input: event.data.text } : { ...receipt, withdrawn: true };
      return ok({ ...t, messages, last_seq: seq });
    }
    case "agent.steered": {
      const { message_id, parent_message_id, text, from, attachments } = event.data;
      if (hasSteer(t, message_id)) return ok({ ...t, last_seq: seq });
      const idx = parent_message_id ? findTurnIndex(t.entries, parent_message_id) : activeTurnIndex(t.entries);
      if (idx < 0 && t.has_more) return { transcript: t, gap: true };
      const read_at = t.early_steer_reads.find(([id]) => id === message_id)?.[1] ?? null;
      const early_steer_reads = t.early_steer_reads.filter(([id]) => id !== message_id);
      const fields = { message_id, parent_message_id: parent_message_id ?? null, from: from ?? null, text, ...(attachments?.length ? { attachments } : {}), read_at, seq };
      if (idx < 0) return ok({ ...t, early_steer_reads, entries: [...t.entries, { kind: "unattached_steer", at: event.ts, ...fields }], last_seq: seq });
      const entries = t.entries.slice();
      const turn = entries[idx] as TurnEntry;
      entries[idx] = { ...turn, items: [...turn.items, { type: "steer", accepted_at: event.ts, ...fields }] };
      return ok({ ...t, entries, early_steer_reads, last_seq: seq });
    }
    case "agent.steer_read": {
      const mid = event.data.message_id;
      const entries = t.entries.slice();
      for (let i = entries.length - 1; i >= 0; i--) {
        const entry = entries[i];
        if (entry.kind === "unattached_steer" && entry.message_id === mid) {
          entries[i] = { ...entry, read_at: entry.read_at ?? event.ts };
          return ok({ ...t, entries, last_seq: seq });
        }
        if (entry.kind !== "turn") continue;
        const idx = entry.items.findIndex((item) => item.type === "steer" && item.message_id === mid);
        if (idx < 0) continue;
        const items = entry.items.slice();
        const item = items[idx] as Extract<TranscriptItem, { type: "steer" }>;
        items[idx] = { ...item, read_at: item.read_at ?? event.ts };
        entries[i] = { ...entry, items };
        return ok({ ...t, entries, last_seq: seq });
      }
      if (t.early_steer_reads.some(([id]) => id === mid)) return ok({ ...t, last_seq: seq });
      if (t.has_more) return { transcript: t, gap: true };
      const early_steer_reads: Transcript["early_steer_reads"] = [...t.early_steer_reads, [mid, event.ts]];
      early_steer_reads.sort(([a], [b]) => a.localeCompare(b));
      return ok({ ...t, early_steer_reads, last_seq: seq });
    }
    case "agent.turn_started": {
      const { message_id } = event.data;
      if (findTurnIndex(t.entries, message_id) >= 0) return ok({ ...t, last_seq: seq });
      const index = receiptIndex(t.messages).get(message_id);
      if (index === undefined && t.has_more) return { transcript: t, gap: true };
      const messages = t.messages.slice();
      if (index !== undefined) {
        if (messages[index].execution_seq !== null) return ok({ ...t, last_seq: seq });
        messages[index] = { ...messages[index], execution_seq: seq };
      }
      const turn: TurnEntry = { kind: "turn", seq, message_id, started_at: event.ts, last_output_at: event.ts, completed_at: null, stop_reason: null, items: [] };
      return ok({ ...t, messages, entries: [...t.entries, turn], last_seq: seq });
    }
    case "agent.turn_completed":
      return withTurn(t, seq, event.data.message_id, (x) => x.completed_at ? x : { ...x, completed_at: event.ts, stop_reason: event.data.stop_reason }, carryExit);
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
        { outputAt: event.ts },
        carryExit,
      );
    }
    case "agent.tool_observed": {
      const { key } = event.data;
      if (key.agent_id !== t.agent.id) return ok({ ...t, last_seq: seq });
      const index = findTurnIndex(t.entries, key.message_id);
      if (index < 0) return t.has_more ? { transcript: t, gap: true } : ok({ ...t, last_seq: seq });
      const turn = t.entries[index] as TurnEntry;
      const projected = projectToolObservation(turn.items, event.data);
      if (projected === "gap") return { transcript: t, gap: true };
      if (!projected) return ok({ ...t, last_seq: seq });
      const entries = t.entries.slice();
      entries[index] = { ...turn, items: projected.items, last_output_at: advanceOutputAt(turn.last_output_at, event.ts) };
      return ok({ ...t, entries, last_seq: seq });
    }
    // Replay historical display-only events through the authoritative Hub projection.
    case "agent.tool_call":
    case "agent.tool_call_updated":
    case "agent.tool_output":
    case "agent.tool_detail":
      return { transcript: t, gap: true };
    // The driver correlates session and turn boundaries before persisting observations.
    // Orphans have no established call and remain diagnostic events only.
    case "agent.tool_session":
    case "agent.tool_turn":
    case "agent.tool_orphan":
      return ok({ ...t, last_seq: seq });
    case "agent.turn_diff": {
      const { message_id, diff, source } = event.data;
      const idx = message_id ? findTurnIndex(t.entries, message_id) : activeTurnIndex(t.entries);
      if (idx < 0) return t.has_more ? { transcript: t, gap: true } : ok({ ...t, last_seq: seq });
      const entries = t.entries.slice();
      entries[idx] = { ...(entries[idx] as TurnEntry), diff: turnStat(diff, source) };
      return ok({ ...t, entries, last_seq: seq });
    }
    case "agent.approval_resolved":
    case "agent.approval_delivered": {
      if (event.data.key.agent_id !== t.agent.id) return ok({ ...t, last_seq: seq });
      const index = t.entries.findIndex(entry => entry.kind === "approval" && sameApprovalKey(entry.receipt.key, event.data.key));
      // A later receipt can update an anchor outside the current page. Recover full history
      // before inventing a second anchor for the same approval.
      if (index < 0 && t.has_more) return { transcript: t, gap: true };
      const entries = t.entries.slice();
      if (index < 0) entries.push(foldApproval(undefined, event));
      else entries[index] = foldApproval(entries[index] as ApprovalEntry, event);
      return ok({ ...t, entries, last_seq: seq });
    }
    case "agent.permission": {
      const { kind, title, decision } = event.data;
      const idx = runningTurnIndex(t.entries);
      return idx >= 0
        ? appendTurnItem(t, idx, seq, { type: "permission", kind, title, decision }, carryExit)
        : pushNotice("info", `${title} · 审批结果未知（历史记录）`);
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
      return ok({ ...t, last_seq: seq });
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

function activeTurnIndex(entries: readonly TimelineEntry[]): number {
  const running = runningTurnIndex(entries);
  return running >= 0 ? running : entries.findLastIndex((entry) => entry.kind === "turn");
}

function hasSteer(t: Transcript, id: string): boolean {
  return t.entries.some((entry) => entry.kind === "unattached_steer" && entry.message_id === id ||
    entry.kind === "turn" && entry.items.some((item) => item.type === "steer" && item.message_id === id));
}

function appendTurnItem(t: Transcript, index: number, seq: number, item: TranscriptItem, carry: Carry): FoldResult {
  const entries = t.entries.slice();
  const target = entries[index] as TurnEntry;
  entries[index] = { ...target, items: [...target.items, item] };
  return { transcript: carry({ ...t, entries, last_seq: seq }), gap: false };
}

function withTurn(t: Transcript, seq: number, messageId: string, change: (turn: TurnEntry) => TurnEntry, carry: Carry): FoldResult {
  const i = findTurnIndex(t.entries, messageId);
  if (i < 0) return t.has_more ? { transcript: t, gap: true } : { transcript: carry({ ...t, last_seq: seq }), gap: false };
  const entries = t.entries.slice();
  entries[i] = change(entries[i] as TurnEntry);
  return { transcript: carry({ ...t, entries, last_seq: seq }), gap: false };
}

function withActiveTurn(
  t: Transcript,
  seq: number,
  change: (items: TranscriptItem[]) => TranscriptItem[] | undefined,
  opts: { outputAt?: string },
  carry: Carry,
): FoldResult {
  const index = activeTurnIndex(t.entries);
  if (index < 0) return t.has_more ? { transcript: t, gap: true } : { transcript: carry({ ...t, last_seq: seq }), gap: false };
  const entries = t.entries.slice();
  const target = entries[index] as TurnEntry;
  const items = change(target.items);
  if (!items) return { transcript: t, gap: true };
  entries[index] = {
    ...target,
    items,
    ...(opts.outputAt
      ? { last_output_at: advanceOutputAt(target.last_output_at, opts.outputAt) }
      : {}),
  };
  return { transcript: carry({ ...t, entries, last_seq: seq }), gap: false };
}
