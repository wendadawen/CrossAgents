import type { Event as HubEvent } from "@bindings/Event";
import type { Transcript } from "@bindings/Transcript";
import { withEarlier } from "./conversationMeta.ts";
import { eventBelongsToAgent, turnsOf } from "./transcriptFold.ts";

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
    typeof candidate.last_seq !== "number" ||
    !Number.isFinite(candidate.last_seq) ||
    !candidate.agent ||
    typeof candidate.agent !== "object" ||
    typeof candidate.agent.id !== "string"
  ) {
    throw new Error("Hub 返回的对话数据格式不兼容，请重启升级 Hub 后重试");
  }
  return candidate as Transcript;
}

/**
 * Replays SSE events buffered while a transcript snapshot HTTP request was in flight,
 * filtered strictly to events belonging to this agent (or its led work group).
 */
export function reconcileTranscriptWithBuffer(
  snapshot: Transcript,
  buffered: readonly HubEvent[],
  apply: (t: Transcript, e: HubEvent) => Transcript,
): Transcript {
  let acc = snapshot;
  const ordered = buffered
    .filter((event) => event.seq > snapshot.last_seq && eventBelongsToAgent(event, snapshot.agent.id, snapshot.work_id))
    .slice()
    .sort((a, b) => a.seq - b.seq);
  for (const event of ordered) {
    if (event.seq <= acc.last_seq) continue;
    const next = apply(acc, event);
    if (next !== acc) acc = next;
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
    ? eventBelongsToAgent(event, current.agent.id, current.work_id)
    : eventBelongsToAgent(event, requestedKey);
}

/** True once the hub's transcript contains `messageId` (as its own turn or an inserted steer). */
export function transcriptContainsMessage(
  t: Transcript | undefined,
  messageId: string,
): boolean {
  if (!t) return false;
  return turnsOf(t).some(
    (turn) =>
      turn.message_id === messageId ||
      turn.items.some((item) => item.type === "steer" && item.message_id === messageId),
  );
}

/**
 * Prepends an older page fetched for `asked` (the transcript the request started from) onto
 * `now`. Gives up (undefined) when the live transcript is no longer that conversation: another
 * agent, or a head that moved since the request left.
 */
export function applyEarlierPage(asked: Transcript, now: Transcript | undefined, older: Transcript): Transcript | undefined {
  if (!now || now.agent.id !== asked.agent.id || now.entries[0]?.seq !== asked.entries[0]?.seq) return undefined;
  return {
    ...now,
    entries: withEarlier(now.entries, older.entries),
    has_more: older.has_more ?? false,
    total_entries: older.total_entries ?? now.total_entries,
  };
}
