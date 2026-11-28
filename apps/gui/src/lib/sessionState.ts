import type { Event as HubEvent } from "@bindings/Event";
import type { Transcript } from "@bindings/Transcript";

/**
 * Replays SSE events buffered while a transcript snapshot HTTP request was in flight.
 * Ensures fast turns completing before `/transcript` arrives are never dropped into limbo.
 */
export function reconcileTranscriptWithBuffer(
  snapshot: Transcript,
  buffered: readonly HubEvent[],
  apply: (t: Transcript, e: HubEvent) => Transcript,
): Transcript {
  let acc = snapshot;
  const ordered = buffered
    .filter((event) => event.seq > snapshot.last_seq)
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
 * Decides whether a freshly resolved `/transcript` response should replace client state.
 * Forced reloads (on mount, reconnect, hub reset, or post-send reconciliation) always win over
 * older snapshots even if unrelated global events bumped local state in the meantime.
 */
export function shouldAcceptTranscriptResponse(opts: {
  mine: number;
  applied: number;
  force: boolean;
  current: Transcript | undefined;
  incoming: Transcript;
}): boolean {
  if (opts.mine <= opts.applied) return false;
  if (opts.force || !opts.current) return true;
  return opts.incoming.last_seq >= opts.current.last_seq;
}

/** True once the hub's transcript contains `messageId` (as its own turn or an inserted steer). */
export function transcriptContainsMessage(
  t: Transcript | undefined,
  messageId: string,
): boolean {
  if (!t) return false;
  return t.turns.some(
    (turn) =>
      turn.message_id === messageId ||
      turn.items.some((item) => item.type === "steer" && item.message_id === messageId),
  );
}
