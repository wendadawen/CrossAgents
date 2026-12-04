// A session's conversation: `GET /v1/agents/{key}/transcript`, then the agent's live events
// folded through the strictly monotonic reducer (`lib/transcriptFold.ts`).

import { useCallback, useEffect, useRef, useState } from "react";
import type { TimelineEntry } from "@bindings/TimelineEntry";
import type { Transcript } from "@bindings/Transcript";
import type { TranscriptItem } from "@bindings/TranscriptItem";
import type { TranscriptTurn } from "@bindings/TranscriptTurn";
import { noteTranscriptReceipts } from "./activity";
import { noteDelivery } from "./activityDelivery";
import { api, errorText } from "../api";
import { onHubReset } from "./hubCacheStore";
import { onHubEvent, useConnectionStatus, type HubEvent } from "../hubEvents";
import {
  applyEarlierPage,
  assertValidTranscript,
  isSessionEventRelevant,
  keepTranscriptHistory,
  matchesDelivery,
  reconcileTranscriptWithBuffer,
  shouldAcceptTranscriptResponse,
  transcriptContainsMessage,
} from "../lib/sessionState";
import { applyEvent, applyTranscriptEvent } from "../lib/transcriptFold";
import { toolCallNeedsDetail } from "../lib/toolcallObservation";
import { useToolCallDetail } from "./toolDetail";
import { onOutboxDelivered } from "./outbox";

export type { TimelineEntry, Transcript, TranscriptItem, TranscriptTurn };
export { applyEvent, toolCallNeedsDetail, useToolCallDetail };

export type SessionState = {
  transcript?: Transcript;
  error?: string;
  reload: () => void;
  /** Fetches entries with `seq < entries[0].seq` (`all`: every older entry, else one page). */
  loadEarlier: (all?: boolean) => Promise<TimelineEntry[]>;
};

const MAX_PENDING_PER_AGENT = 2000;

export function useSession(key: string, opts?: { page?: number }): SessionState {
  const page = opts?.page;
  const [transcript, setTranscript] = useState<Transcript>();
  const [error, setError] = useState<string>();
  const current = useRef<Transcript | undefined>(undefined);
  const errorRef = useRef<string | undefined>(undefined);
  const generation = useRef(0);
  const applied = useRef(0);
  const pending = useRef<HubEvent[]>([]);
  const reconcileTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const gapTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const flushRaf = useRef<number | null>(null);
  const needsFullHistory = useRef(false);
  const blocked = useRef(false);
  const status = useConnectionStatus();
  const prevStatus = useRef(status);

  const cancelScheduledFlush = () => {
    if (flushRaf.current !== null && typeof cancelAnimationFrame === "function") {
      cancelAnimationFrame(flushRaf.current);
      flushRaf.current = null;
    }
  };
  const scheduleOutputFlush = () => {
    if (typeof requestAnimationFrame !== "function") {
      setTranscript(current.current);
      return;
    }
    if (flushRaf.current !== null) return;
    flushRaf.current = requestAnimationFrame(() => {
      flushRaf.current = null;
      if (current.current) setTranscript(current.current);
    });
  };

  const earlier = useRef<Promise<TimelineEntry[]> | undefined>(undefined);

  const reload = useCallback(() => {
    const mine = ++generation.current;
    // The reducer needs the complete tool payload as its baseline for subsequent SSE deltas.
    // Keep the already loaded history in the snapshot window when recovering a connection.
    const limit = page && !needsFullHistory.current ? Math.max(page, current.current?.entries.length ?? 0) : undefined;
    needsFullHistory.current = false;
    api
      .transcript(key, { limit, slim: false, all: limit === undefined })
      .then((raw) => {
        if (mine !== generation.current) return;
        const fetched = assertValidTranscript(raw);
        const merged = page ? keepTranscriptHistory(current.current, fetched) : fetched;
        const outstandingDelivery = pending.current.findLast((e) => e.type === "agent.delivery_changed" && e.seq > fetched.last_seq);
        const reconciled = reconcileTranscriptWithBuffer(merged, pending.current, applyEvent, true);
        if (
          !shouldAcceptTranscriptResponse({
            mine,
            applied: applied.current,
            current: current.current,
            incoming: reconciled,
          })
        ) {
          if (mine === generation.current) {
            applied.current = mine;
            pending.current = current.current
              ? pending.current.filter((e) => e.seq > current.current!.last_seq)
              : [];
          }
          return;
        }
        if (mine === generation.current) {
          pending.current = pending.current.filter((e) => e.seq > reconciled.last_seq);
        }
        applied.current = mine;
        blocked.current = pending.current.some((event) => event.seq > reconciled.last_seq);
        if (blocked.current) { needsFullHistory.current = Boolean(reconciled.has_more); scheduleGapCatchup(); }
        cancelScheduledFlush();
        current.current = reconciled;
        noteDelivery(reconciled.agent.id, reconciled.delivery, fetched.last_seq);
        noteTranscriptReceipts(reconciled);
        errorRef.current = undefined;
        setTranscript(reconciled);
        setError(undefined);
        // Buffered delivery snapshots beyond the durable ceiling can predate the live GET.
        // Only a new GET, started after observing the conflicting event, can settle the overlap.
        if (outstandingDelivery?.type === "agent.delivery_changed" && !matchesDelivery(fetched, outstandingDelivery)) scheduleGapCatchup();
      })
      .catch((err) => {
        if (mine !== generation.current) return;
        applied.current = mine;
        const msg = errorText(err);
        errorRef.current = msg;
        setError(msg);
      });
  }, [key, page]);

  const scheduleGapCatchup = () => {
    if (gapTimer.current !== undefined) return;
    gapTimer.current = setTimeout(() => {
      gapTimer.current = undefined;
      reload();
    }, 150);
  };

  useEffect(() => {
    applied.current = generation.current;
    current.current = undefined;
    blocked.current = false;
    needsFullHistory.current = false;
    errorRef.current = undefined;
    pending.current = [];
    earlier.current = undefined;
    clearTimeout(reconcileTimer.current);
    clearTimeout(gapTimer.current);
    gapTimer.current = undefined;
    cancelScheduledFlush();
    setTranscript(undefined);
    setError(undefined);
    reload();
    const offEvent = onHubEvent((event) => {
      const t = current.current;
      // Filter buffered events strictly to this session (by known agent/work id, or requested `key` before first snapshot).
      if (!isSessionEventRelevant(event, t, key)) return;

      if (!t || blocked.current || generation.current > applied.current) {
        if (!t || event.seq > t.last_seq) {
          if (!pending.current.some((e) => e.seq === event.seq)) {
            pending.current.push(event);
            if (pending.current.length > MAX_PENDING_PER_AGENT) {
              // Buffer overflow for this single agent: keep tail and schedule catchup.
              pending.current = pending.current.slice(-MAX_PENDING_PER_AGENT);
              scheduleGapCatchup();
            }
          }
        }
      }
      if (!t || event.seq <= t.last_seq || blocked.current) return;
      // Delivery has no snapshot sequence of its own. Preserve the GET's real inbox
      // through conflicting replay and query only on a delivery disagreement, never on output.
      const delivery = event.type === "agent.delivery_changed";
      if (event.type === "run.created" && (t.work_id || event.data.run.work_id) ||
        event.type === "work.updated" && event.data.work.lead === t.agent.id) scheduleGapCatchup();
      if (delivery && !matchesDelivery(t, event)) scheduleGapCatchup();
      const { transcript: next, gap } = applyTranscriptEvent(t, event, delivery);
      if (gap) {
        blocked.current = true;
        if (!pending.current.some((e) => e.seq === event.seq)) pending.current.push(event);
        needsFullHistory.current = Boolean(t.has_more);
        scheduleGapCatchup();
        return;
      }
      if (next !== t) {
        current.current = next;
        if (event.type === "agent.output" || (event.type === "agent.tool_observed" && event.data.output_delta !== null && !event.data.lifecycle && !event.data.started && !event.data.detail_snapshot)) {
          scheduleOutputFlush();
        } else {
          cancelScheduledFlush();
          setTranscript(next);
        }
      }
    });
    const offReset = onHubReset(() => {
      clearTimeout(reconcileTimer.current);
      clearTimeout(gapTimer.current);
      gapTimer.current = undefined;
      cancelScheduledFlush();
      pending.current = [];
      earlier.current = undefined;
      current.current = undefined;
      blocked.current = false;
      needsFullHistory.current = false;
      errorRef.current = undefined;
      setTranscript(undefined);
      setError(undefined);
      reload();
    });
    const offDelivered = onOutboxDelivered((agentId, messageId) => {
      if (agentId !== key && agentId !== current.current?.agent.id) return;
      if (transcriptContainsMessage(current.current, messageId)) return;
      clearTimeout(reconcileTimer.current);
      reconcileTimer.current = setTimeout(() => {
        if (!transcriptContainsMessage(current.current, messageId)) {
          reload();
        }
      }, 450);
    });
    return () => {
      clearTimeout(reconcileTimer.current);
      clearTimeout(gapTimer.current);
      gapTimer.current = undefined;
      cancelScheduledFlush();
      offEvent();
      offReset();
      offDelivered();
    };
  }, [key, page, reload]);

  // Reconcile whenever transport transitions into `"connected"` (including cold-start
  // where the first `/transcript` ran while SSE was still connecting with `?live=true`).
  useEffect(() => {
    const prev = prevStatus.current;
    prevStatus.current = status;
    if (status === "connected" && prev !== "connected") {
      reload();
    }
  }, [status, reload]);

  const loadEarlier = (all = false): Promise<TimelineEntry[]> => {
    const t = current.current;
    const firstSeq = t?.entries[0]?.seq;
    if (!page || !t?.has_more || firstSeq === undefined) return Promise.resolve([]);
    if (earlier.current) return earlier.current;
    const asked: Promise<TimelineEntry[]> = api.transcript(key, { limit: all ? undefined : page, before: firstSeq, slim: false }).then(
      (rawOlder) => {
        if (earlier.current !== asked) return [];
        const older = assertValidTranscript(rawOlder);
        const next = applyEarlierPage(t, current.current, older);
        if (!next) return [];
        current.current = next;
        setTranscript(next);
        return older.entries;
      },
    );
    earlier.current = asked;
    const done = () => {
      if (earlier.current === asked) earlier.current = undefined;
    };
    asked.then(done, done);
    return asked;
  };

  return { transcript, error, reload, loadEarlier };
}
