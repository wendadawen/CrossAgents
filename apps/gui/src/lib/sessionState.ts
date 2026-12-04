import type { Event as HubEvent } from "@bindings/Event";
import type { Transcript } from "@bindings/Transcript";
import { keepEarlier, withEarlier } from "./conversationMeta.ts";
import { applyTranscriptEvent, eventBelongsToAgent, receiptOf, turnsOf } from "./transcriptFold.ts";

/**
 * Validates the minimal shape of a Hub `/transcript` payload before folding or merging it.
 * Rejects incompatible legacy payloads (such as `{ turns: [...] }`) with a clear error instead
 * of crashing inside `.then()` or leaving the session frozen on `加载中…`.
 */
export function assertValidTranscript(raw: unknown): Transcript {
  const candidate = raw as Partial<Transcript> | null | undefined;
  if (
    !candidate ||
    typeof candidate !== "object" ||
    !Array.isArray(candidate.entries) ||
    !Array.isArray(candidate.messages) ||
    !Array.isArray(candidate.pending) ||
    !candidate.delivery || typeof candidate.delivery.queued !== "number" ||
    !Array.isArray(candidate.early_steer_reads) ||
    !(candidate.active_turn === null || typeof candidate.active_turn?.seq === "number") ||
    typeof candidate.last_seq !== "number" ||
    !Number.isFinite(candidate.last_seq) ||
    !candidate.agent ||
    typeof candidate.agent !== "object" ||
    typeof candidate.agent.id !== "string"
  ) {
    throw new Error("Hub 返回的对话数据格式不兼容，请重启升级 Hub 后重试");
  }
  const t = candidate as Transcript;
  if (new Set(t.messages.map((m) => m.message_id)).size !== t.messages.length ||
    new Set(t.pending).size !== t.pending.length || t.pending.some((id) => !receiptOf(t, id)) || t.delivery.queued !== t.pending.length ||
    t.entries.some((entry, i) => i > 0 && t.entries[i - 1].seq >= entry.seq) ||
    (t.active_turn !== null && (t.active_turn.completed_at !== null || t.entries.some((entry) => entry.seq === t.active_turn?.seq)))) {
    throw new Error("Hub 返回的对话数据格式不兼容，请重启升级 Hub 后重试");
  }
  return t;
}

/**
 * Replays SSE events buffered while a transcript snapshot HTTP request was in flight,
 * filtered strictly to events belonging to this agent (or its led work group).
 */
export function reconcileTranscriptWithBuffer(
  snapshot: Transcript,
  buffered: readonly HubEvent[],
  apply: (t: Transcript, e: HubEvent) => Transcript,
  preserveLiveDelivery = false,
): Transcript {
  let acc = snapshot;
  const ordered = buffered
    .filter((event) => event.seq > snapshot.last_seq)
    .slice()
    .sort((a, b) => a.seq - b.seq);
  for (const event of ordered) {
    if (event.seq <= acc.last_seq || !eventBelongsToAgent(event, acc.agent.id, acc.work_id, acc.entries)) continue;
    // An HTTP inbox is live even when last_seq is behind. Only reconcile delivery from
    // a subsequent GET when the stream disagrees; its durable cursor can still progress.
    if (preserveLiveDelivery && event.type === "agent.delivery_changed") {
      acc = applyTranscriptEvent(acc, event, true).transcript;
      continue;
    }
    const next = apply(acc, event);
    if (next === acc) break;
    acc = next;
  }
  return acc;
}

/**
 * Strictly monotonic transcript acceptance guard.
 * There is NO `force` bypass: an older snapshot (`incoming.last_seq < current.last_seq`)
 * can never overwrite newer live state, making ABCD -> AB rollback structurally impossible.
 */
export function shouldAcceptTranscriptResponse(opts: {
  mine: number;
  applied: number;
  current: Transcript | undefined;
  incoming: Transcript;
}): boolean {
  if (opts.mine <= opts.applied) return false;
  if (!opts.current) return true;
  if (opts.incoming.last_seq < opts.current.last_seq) return false;
  // Equal seq: never shrink entries if live state already folded more items.
  if (opts.incoming.last_seq === opts.current.last_seq && opts.incoming.entries.length < opts.current.entries.length) {
    return false;
  }
  return true;
}

/** True when a hub event belongs to the current session (or requested agent key before first snapshot). */
export function isSessionEventRelevant(
  event: HubEvent,
  current: Transcript | undefined,
  requestedKey: string,
): boolean {
  return current
    ? eventBelongsToAgent(event, current.agent.id, current.work_id, current.entries)
    : eventBelongsToAgent(event, requestedKey);
}

/** True once the Hub has a durable receipt, refusal, execution or steer for the message. */
export function transcriptContainsMessage(
  t: Transcript | undefined,
  messageId: string,
): boolean {
  if (!t) return false;
  return !!receiptOf(t, messageId) || t.entries.some((entry) =>
    (entry.kind === "input_refused" || entry.kind === "unattached_steer") && entry.message_id === messageId) || turnsOf(t).some(
    (turn) =>
      turn.message_id === messageId ||
      turn.items.some((item) => item.type === "steer" && item.message_id === messageId),
  );
}

/** The latest snapshot wins for shared receipts; earlier pages fill only absent references. */
function mergeMessages(preferred: Transcript, other: Transcript, entries: Transcript["entries"]): Transcript["messages"] {
  const messages = new Map(preferred.messages.map((message) => [message.message_id, message]));
  const ids = new Set(entries.flatMap((entry) => entry.kind === "receipt" || entry.kind === "turn" ? [entry.message_id] : []));
  for (const message of other.messages) {
    if (ids.has(message.message_id) && !messages.has(message.message_id)) messages.set(message.message_id, message);
  }
  return [...messages.values()].sort((a, b) => a.accepted_seq - b.accepted_seq);
}

export function keepTranscriptHistory(current: Transcript | undefined, incoming: Transcript): Transcript {
  if (!current || current.agent.id !== incoming.agent.id) return incoming;
  const merged = keepEarlier(current, incoming);
  const active = incoming.active_turn;
  const entries = active ? merged.entries.map((entry) => entry.seq === active.seq ? { kind: "turn" as const, ...active } : entry) : merged.entries;
  return { ...merged, entries, messages: mergeMessages(incoming, current, entries), active_turn: active && entries.some((entry) => entry.seq === active.seq) ? null : active };
}

/** Prepends an earlier page while preserving the current inbox, execution and updated receipts. */
export function applyEarlierPage(asked: Transcript, now: Transcript | undefined, older: Transcript): Transcript | undefined {
  if (!now || now.agent.id !== asked.agent.id || now.agent.id !== older.agent.id || now.entries[0]?.seq !== asked.entries[0]?.seq) return undefined;
  const active = now.active_turn;
  const entries = withEarlier(now.entries, older.entries).map((entry) => active && entry.seq === active.seq ? { kind: "turn" as const, ...active } : entry);
  return {
    ...now,
    entries,
    messages: mergeMessages(now, older, entries),
    active_turn: active && entries.some((entry) => entry.seq === active.seq) ? null : active,
    has_more: older.has_more ?? false,
    total_entries: now.total_entries ?? older.total_entries,
  };
}

/** The GET inbox is live, while last_seq only covers the persisted timeline. A conflicting
 * SSE delivery after this ceiling may already be superseded by the GET. Reconcile the live
 * inbox on that event; continue folding unrelated durable events without changing its state. */
export function matchesDelivery(t: Transcript, event: Extract<HubEvent, { type: "agent.delivery_changed" }>): boolean {
  return t.delivery.state === event.data.delivery.state && t.delivery.queued === event.data.delivery.queued &&
    !!event.data.pending && event.data.pending.length === t.pending.length && event.data.pending.every((id, i) => id === t.pending[i]);
}
