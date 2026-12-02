// A session's conversation: `GET /v1/agents/{key}/transcript`, then the agent's live events
// folded through the strictly monotonic reducer (`lib/transcriptFold.ts`).

import { useEffect, useRef, useState } from "react";
import type { QueuedReason } from "@bindings/QueuedReason";
import type { TimelineEntry } from "@bindings/TimelineEntry";
import type { Transcript } from "@bindings/Transcript";
import type { TranscriptItem } from "@bindings/TranscriptItem";
import type { TranscriptTurn } from "@bindings/TranscriptTurn";
import { noteDelivery } from "./activity";
import { api, errorText } from "../api";
import { onHubReset } from "./hubCacheStore";
import { onHubEvent, useConnectionStatus, type HubEvent } from "../hubEvents";
import { keepEarlier, withEarlier } from "../lib/conversationMeta";
import {
  assertValidTranscript,
  reconcileTranscriptWithBuffer,
  shouldAcceptTranscriptResponse,
  transcriptContainsMessage,
} from "../lib/sessionState";
import { applyEvent, applyTranscriptEvent, eventBelongsToAgent } from "../lib/transcriptFold";
import { toolCallNeedsDetail, useToolCallDetail } from "../lib/toolDetail";
import { onOutboxDelivered } from "./outbox";

export type { TimelineEntry, Transcript, TranscriptItem, TranscriptTurn };
export { applyEvent, toolCallNeedsDetail, useToolCallDetail };

export type TurnExtras = {
  queued_reason?: QueuedReason;
};

export const turnExtras = (turn: TranscriptTurn): TurnExtras => turn as TranscriptTurn & TurnExtras;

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

  const reload = () => {
    const mine = ++generation.current;
    api
      .transcript(key, page ? { limit: page } : undefined)
      .then((raw) => {
        const fetched = assertValidTranscript(raw);
        const merged = page ? keepEarlier(current.current, fetched) : fetched;
        const reconciled = reconcileTranscriptWithBuffer(merged, pending.current, applyEvent);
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
        cancelScheduledFlush();
        current.current = reconciled;
        errorRef.current = undefined;
        setTranscript(reconciled);
        setError(undefined);
      })
      .catch((err) => {
        if (mine === generation.current) {
          applied.current = mine;
        }
        if (mine >= applied.current) {
          const msg = errorText(err);
          errorRef.current = msg;
          setError(msg);
        }
      });
  };

  const scheduleGapCatchup = () => {
    clearTimeout(gapTimer.current);
    gapTimer.current = setTimeout(() => reload(), 150);
  };

  useEffect(() => {
    applied.current = generation.current;
    current.current = undefined;
    errorRef.current = undefined;
    pending.current = [];
    earlier.current = undefined;
    clearTimeout(reconcileTimer.current);
    clearTimeout(gapTimer.current);
    cancelScheduledFlush();
    setTranscript(undefined);
    setError(undefined);
    reload();
    const offEvent = onHubEvent((event) => {
      const t = current.current;
      // Filter buffered events strictly to this session once its agent id is known, so
      // noisy events from other agents can never crowd out this conversation's buffer.
      const targetId = t?.agent.id ?? key;
      const relevant = !t || eventBelongsToAgent(event, t.agent.id, t.work_id);
      if (!relevant && eventBelongsToAgent(event, targetId)) {
        // Still capture while `key` itself is an agent UUID before first snapshot returns.
      } else if (!relevant) {
        return;
      }

      if (!t || generation.current > applied.current) {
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
      if (!t || event.seq <= t.last_seq) return;
      const { transcript: next, gap } = applyTranscriptEvent(t, event);
      if (gap) {
        scheduleGapCatchup();
        return;
      }
      if (next !== t) {
        current.current = next;
        if (event.type === "agent.output" || event.type === "agent.tool_output") {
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
      cancelScheduledFlush();
      pending.current = [];
      current.current = undefined;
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
      cancelScheduledFlush();
      offEvent();
      offReset();
      offDelivered();
    };
  }, [key, page]);

  // Reconcile whenever transport transitions into `"connected"` (including cold-start
  // where the first `/transcript` ran while SSE was still connecting with `?live=true`).
  useEffect(() => {
    const prev = prevStatus.current;
    prevStatus.current = status;
    if (status === "connected" && prev !== "connected") {
      reload();
    }
  }, [status]);

  useEffect(() => {
    if (transcript) noteDelivery(transcript.agent.id, transcript.delivery);
  }, [transcript]);

  const loadEarlier = (all = false): Promise<TimelineEntry[]> => {
    const t = current.current;
    const firstSeq = t?.entries[0]?.seq;
    if (!page || !t?.has_more || firstSeq === undefined) return Promise.resolve([]);
    if (earlier.current) return earlier.current;
    const asked = api.transcript(key, all ? { before: firstSeq } : { limit: page, before: firstSeq }).then(
      (rawOlder) => {
        const older = assertValidTranscript(rawOlder);
        const now = current.current;
        if (!now || now.entries[0]?.seq !== firstSeq) return [];
        const next: Transcript = {
          ...now,
          entries: withEarlier(now.entries, older.entries),
          has_more: older.has_more ?? false,
          total_entries: older.total_entries ?? now.total_entries,
        };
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
