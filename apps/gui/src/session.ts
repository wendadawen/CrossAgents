// A session's conversation: `GET /v1/agents/{key}/transcript`, then the agent's live events
// folded in the same way the hub does (crates/hub/src/transcript.rs). Re-fetched when the
// event stream reconnects, so a gap heals itself.

import { useEffect, useRef, useState } from "react";
import type { QueuedReason } from "@bindings/QueuedReason";
import type { Transcript } from "@bindings/Transcript";
import type { TranscriptItem } from "@bindings/TranscriptItem";
import type { TranscriptTurn } from "@bindings/TranscriptTurn";
import { noteDelivery } from "./activity";
import { api, errorText } from "./api";
import { onHubEvent, onHubReset, useConnectionStatus, type HubEvent } from "./hub";
import { keepEarlier, withEarlier, withoutWithdrawn } from "./lib/conversation";
import { turnStat } from "./lib/diff";
import { mergeUsage } from "./lib/mergeUsage";
import {
  reconcileTranscriptWithBuffer,
  shouldAcceptTranscriptResponse,
  transcriptContainsMessage,
} from "./lib/sessionState";
import { onOutboxDelivered } from "./outbox";

export type { Transcript, TranscriptItem, TranscriptTurn };

/**
 * A turn as this client keeps it: the hub's fields, plus what only the live events say. The
 * transcript endpoint does not carry these; a message's own row keeps them from submit to end
 * (docs/tasks/DELIVERY-AUDIT.md §2, §8 P0-1).
 */
export type TurnExtras = {
  /** Why the message waits, while it has not started. */
  queued_reason?: QueuedReason;
};

/** The extras of a turn (`TranscriptTurn` from a binding that has no fields for them). */
export const turnExtras = (turn: TranscriptTurn): TurnExtras => turn as TranscriptTurn & TurnExtras;

export type SessionState = {
  transcript?: Transcript;
  error?: string;
  reload: () => void;
  /**
   * Fetches the turns before the first one loaded (`all`: every one of them, else a page) and
   * puts them in front; resolves with the turns it added. Only a paged session has any.
   */
  loadEarlier: (all?: boolean) => Promise<TranscriptTurn[]>;
};

/**
 * A session's conversation, kept live. With `page`, only its latest `page` turns are fetched
 * (a conversation of hundreds of turns opens on its last ones; `transcript.has_more` says there
 * are earlier ones and `loadEarlier` brings them); without, all of them.
 */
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
  const status = useConnectionStatus();

  const earlier = useRef<Promise<TranscriptTurn[]> | undefined>(undefined);

  const reload = (force = false) => {
    const mine = ++generation.current;
    api.transcript(key, page ? { limit: page } : undefined).then(
      (fetched) => {
        // A reload of a paged session keeps the earlier pages the person already scrolled to.
        const t = page ? keepEarlier(current.current, fetched) : fetched;
        if (
          !shouldAcceptTranscriptResponse({
            mine,
            applied: applied.current,
            force,
            current: current.current,
            incoming: t,
          })
        ) {
          return;
        }
        const reconciled = reconcileTranscriptWithBuffer(t, pending.current, applyEvent);
        if (mine === generation.current) {
          pending.current = pending.current.filter((e) => e.seq > reconciled.last_seq);
        }
        applied.current = mine;
        current.current = reconciled;
        errorRef.current = undefined;
        setTranscript(reconciled);
        setError(undefined);
      },
      (err) => {
        if (mine > applied.current) {
          const msg = errorText(err);
          errorRef.current = msg;
          setError(msg);
        }
      },
    );
  };

  useEffect(() => {
    applied.current = generation.current;
    current.current = undefined;
    errorRef.current = undefined;
    pending.current = [];
    earlier.current = undefined;
    clearTimeout(reconcileTimer.current);
    setTranscript(undefined);
    setError(undefined);
    reload(true);
    const offEvent = onHubEvent((event) => {
      const t = current.current;
      // Buffer events arriving while an initial or forced transcript fetch is in flight so
      // nothing published right around `/transcript` is lost during mobile/relay latency.
      if (!t || generation.current > applied.current) {
        if (!t || event.seq > t.last_seq) {
          if (!pending.current.some((e) => e.seq === event.seq)) {
            pending.current.push(event);
            if (pending.current.length > 500) {
              pending.current = pending.current.slice(-500);
            }
          }
        }
      }
      if (!t || event.seq <= t.last_seq) return;
      const next = applyEvent(t, event);
      if (next !== t) {
        current.current = next;
        setTranscript(next);
      }
    });
    const offReset = onHubReset(() => {
      clearTimeout(reconcileTimer.current);
      pending.current = [];
      current.current = undefined;
      errorRef.current = undefined;
      setTranscript(undefined);
      setError(undefined);
      reload(true);
    });
    const offDelivered = onOutboxDelivered((agentId, messageId) => {
      if (agentId !== key && agentId !== current.current?.agent.id) return;
      if (transcriptContainsMessage(current.current, messageId)) return;
      clearTimeout(reconcileTimer.current);
      reconcileTimer.current = setTimeout(() => {
        if (!transcriptContainsMessage(current.current, messageId)) {
          reload(true);
        }
      }, 450);
    });
    return () => {
      clearTimeout(reconcileTimer.current);
      offEvent();
      offReset();
      offDelivered();
    };
  }, [key, page]);

  useEffect(() => {
    if (status === "connected" && (current.current || errorRef.current)) {
      reload(true);
    }
  }, [status]);

  // The one delivery state every "busy" in the app reads (docs/tasks/DELIVERY-AUDIT.md §1, §8
  // P1-4): the hub answers it from the inbox that admits messages.
  useEffect(() => {
    if (transcript) noteDelivery(transcript.agent.id, transcript.delivery);
  }, [transcript]);

  const loadEarlier = (all = false): Promise<TranscriptTurn[]> => {
    const t = current.current;
    const first = t?.turns[0]?.message_id;
    if (!page || !t?.has_more || !first) return Promise.resolve([]);
    if (earlier.current) return earlier.current;
    const asked = api.transcript(key, all ? { before: first } : { limit: page, before: first }).then(
      (older) => {
        const now = current.current;
        // Replaced meanwhile (a reset, another session): these no longer go in front of it.
        if (!now || now.turns[0]?.message_id !== first) return [];
        const next = { ...now, turns: withEarlier(now.turns, older.turns), has_more: older.has_more ?? false, total_turns: older.total_turns ?? now.total_turns };
        current.current = next;
        setTranscript(next);
        return older.turns;
      },
    );
    earlier.current = asked;
    const done = () => {
      if (earlier.current === asked) earlier.current = undefined;
    };
    asked.then(done, done);
    return asked;
  };

  return { transcript, error, reload: () => reload(true), loadEarlier };
}

/** Returns a new transcript with `event` folded in, or `t` itself if it is unrelated. */
export function applyEvent(t: Transcript, event: HubEvent): Transcript {
  const id = t.agent.id;
  const seq = event.seq;
  const turns = t.turns;
  switch (event.type) {
    case "agent.updated":
      // Profile, model or effort changed: the conversation shows the new card.
      if (event.data.agent.id !== id) return t;
      return { ...t, agent: { ...event.data.agent, status: t.agent.status }, last_seq: seq };
    case "agent.model_changed": {
      // Shown as a note between the turns.
      if (event.data.id !== id) return t;
      const { model, effort, from_model, from_effort } = event.data;
      return { ...t, switches: [...(t.switches ?? []), { at: event.ts, model, effort, from_model, from_effort }], last_seq: seq };
    }
    case "agent.status_changed":
      if (event.data.id !== id) return t;
      return { ...t, agent: { ...t.agent, status: event.data.to }, last_seq: seq };
    case "agent.delivery_changed":
      // What the session does with messages now, from the hub's own inbox (P1-4). activity.ts
      // keeps it for the sidebar; the transcript carries it for this pane.
      if (event.data.id !== id) return t;
      return { ...t, delivery: event.data.delivery, last_seq: seq };
    case "agent.input": {
      if (event.data.id !== id) return t;
      const turn: TranscriptTurn & TurnExtras = {
        message_id: event.data.message_id,
        input: event.data.text,
        from: event.data.from ?? null,
        reply_to: event.data.reply_to,
        thread: event.data.thread,
        reply_excerpt: event.data.reply_excerpt,
        sent_at: event.ts,
        started_at: null,
        completed_at: null,
        stop_reason: null,
        items: [],
        ...(event.data.attachments?.length ? { attachments: event.data.attachments } : {}),
        ...(event.data.notices?.length ? { notices: event.data.notices } : {}),
        ...(event.data.queued_reason ? { queued_reason: event.data.queued_reason } : {}),
      };
      return { ...t, turns: [...turns, turn], last_seq: seq };
    }
    case "agent.input_updated": {
      if (event.data.id !== id) return t;
      const { message_id, text } = event.data;
      return { ...t, turns: turns.map((x) => (x.message_id === message_id && !x.started_at ? { ...x, input: text } : x)), last_seq: seq };
    }
    case "agent.input_withdrawn": {
      if (event.data.id !== id) return t;
      // Withdrawn: it was never sent, so it leaves the conversation (lib/conversation.ts).
      return { ...t, turns: withoutWithdrawn(turns, event.data.message_id), last_seq: seq };
    }
    case "agent.steered": {
      // Handed to the turn running now: it reads this at its next tool boundary. Shown inside
      // that turn, dashed until `agent.steer_read` says the model has it.
      if (event.data.id !== id) return t;
      const { message_id, text, attachments } = event.data;
      const item: TranscriptItem = { type: "steer", message_id, text, read: false, ...(attachments?.length ? { attachments } : {}) };
      return withActive(t, seq, (items) => [...items, item]);
    }
    case "agent.steer_read": {
      if (event.data.id !== id) return t;
      const mid = event.data.message_id;
      return withItem(t, seq, (x) => x.type === "steer" && x.message_id === mid && !x.read, (x) => ({ ...x, read: true }) as TranscriptItem);
    }
    case "agent.turn_started": {
      if (event.data.id !== id) return t;
      const mid = event.data.message_id;
      return withTurn(t, seq, mid, (x) => ({ ...x, started_at: event.ts }));
    }
    case "agent.turn_completed": {
      if (event.data.id !== id) return t;
      const { message_id, stop_reason } = event.data;
      return withTurn(t, seq, message_id, (x) => ({ ...x, completed_at: event.ts, stop_reason }));
    }
    case "agent.output": {
      if (event.data.id !== id) return t;
      const { stream, text } = event.data;
      return withActive(t, seq, (items) => {
        const last = items[items.length - 1];
        if (last?.type === "output" && last.stream === stream) {
          return [...items.slice(0, -1), { ...last, text: last.text + text }];
        }
        return [...items, { type: "output", stream, text }];
      });
    }
    case "agent.tool_call": {
      if (event.data.id !== id) return t;
      const { tool_call_id, title, kind, status } = event.data;
      return withActive(t, seq, (items) => [...items, { type: "tool_call", tool_call_id, title, kind, status }]);
    }
    case "agent.tool_call_updated": {
      if (event.data.id !== id) return t;
      const { tool_call_id, title, status } = event.data;
      return withCall(t, seq, tool_call_id, (item) => ({ ...item, title: title ?? item.title, status: status ?? item.status }));
    }
    case "agent.tool_output": {
      if (event.data.id !== id) return t;
      const { tool_call_id, text } = event.data;
      return withCall(t, seq, tool_call_id, (item) => ({ ...item, output: (item.output ?? "") + text }));
    }
    case "agent.tool_detail": {
      if (event.data.id !== id) return t;
      const { tool_call_id, detail } = event.data;
      return withCall(t, seq, tool_call_id, (item) => ({ ...item, detail }));
    }
    case "agent.turn_diff": {
      if (event.data.id !== id) return t;
      const { message_id, diff, source } = event.data;
      const index = message_id ? t.turns.findIndex((x) => x.message_id === message_id) : activeIndex(t);
      if (index < 0) return { ...t, last_seq: seq };
      const turns = t.turns.slice();
      turns[index] = { ...turns[index], diff: turnStat(diff, source) };
      return { ...t, turns, last_seq: seq };
    }
    case "agent.permission": {
      if (event.data.id !== id) return t;
      const { kind, title, decision } = event.data;
      return withActive(t, seq, (items) => [...items, { type: "permission", kind, title, decision }]);
    }
    case "agent.warning": {
      if (event.data.id !== id) return t;
      const message = event.data.message;
      return withActive(t, seq, (items) => [...items, { type: "warning", message }]);
    }
    case "agent.adopted": {
      if (event.data.id !== id) return t;
      if (!event.data.message_id) return { ...t, last_seq: seq };
      const message = "hub 已重启，这一轮由新的 hub 接管，继续运行";
      return withActive(t, seq, (items) => [...items, { type: "warning", message }]);
    }
    case "agent.exited": {
      // The `agent.error` the hub sends next carries the same message; `error` is set now so
      // that one keeps `exit` (crates/hub/src/transcript.rs does the same).
      if (event.data.id !== id) return t;
      const { cause, code, message } = event.data;
      return { ...t, exit: { cause, code }, error: message, last_seq: seq };
    }
    case "agent.error": {
      if (event.data.id !== id) return t;
      const message = event.data.message;
      const exit = message === t.error ? t.exit : undefined;
      return { ...withActive(t, seq, (items) => [...items, { type: "error", message }]), error: message, exit };
    }
    case "agent.usage": {
      if (event.data.id !== id) return t;
      // A 0 window (the driver does not know it yet) keeps the one known: lib/mergeUsage.ts.
      return { ...t, usage: mergeUsage(t.usage, event.data), last_seq: seq };
    }
    case "agent.context": {
      if (event.data.id !== id || !t.usage) return t;
      return { ...t, usage: { ...t.usage, parts: event.data.parts }, last_seq: seq };
    }
    default:
      return t;
  }
}

type ToolCall = Extract<TranscriptItem, { type: "tool_call" }>;

/** Changes the turn of `messageId` (searching back from the newest); the rest stay the same objects. */
function withTurn(t: Transcript, seq: number, messageId: string, change: (turn: TranscriptTurn) => TranscriptTurn): Transcript {
  const i = t.turns.findLastIndex((x) => x.message_id === messageId);
  if (i < 0) return { ...t, last_seq: seq };
  const turns = t.turns.slice();
  turns[i] = change(turns[i]);
  return { ...t, turns, last_seq: seq };
}

/** Changes one tool call, searching back from the newest turn. */
function withCall(t: Transcript, seq: number, callId: string, change: (item: ToolCall) => ToolCall): Transcript {
  for (let i = t.turns.length - 1; i >= 0; i--) {
    const at = t.turns[i].items.findIndex((x) => x.type === "tool_call" && x.tool_call_id === callId);
    if (at < 0) continue;
    const items = t.turns[i].items.slice();
    items[at] = change(items[at] as ToolCall);
    const turns = t.turns.slice();
    turns[i] = { ...turns[i], items };
    return { ...t, turns, last_seq: seq };
  }
  return { ...t, last_seq: seq };
}

/**
 * Changes the newest item that `match` picks, searching back from the newest turn: only that
 * turn becomes a new object, so the others' memoized rows stay as they are.
 */
function withItem(t: Transcript, seq: number, match: (item: TranscriptItem) => boolean, change: (item: TranscriptItem) => TranscriptItem): Transcript {
  for (let i = t.turns.length - 1; i >= 0; i--) {
    const at = t.turns[i].items.findIndex(match);
    if (at < 0) continue;
    const items = t.turns[i].items.slice();
    items[at] = change(items[at]);
    const turns = t.turns.slice();
    turns[i] = { ...turns[i], items };
    return { ...t, turns, last_seq: seq };
  }
  return { ...t, last_seq: seq };
}

/** The running turn, else the last turn that started; -1 if none. */
function activeIndex(t: Transcript): number {
  let index = -1;
  for (let i = t.turns.length - 1; i >= 0; i--) {
    const turn = t.turns[i];
    if (turn.started_at && !turn.completed_at) return i;
    if (index < 0 && turn.started_at) index = i;
  }
  return index;
}

/** Changes the items of the running turn, else of the last turn that started. */
function withActive(t: Transcript, seq: number, change: (items: TranscriptItem[]) => TranscriptItem[]): Transcript {
  const index = activeIndex(t);
  if (index < 0) return { ...t, last_seq: seq };
  const turns = t.turns.slice();
  turns[index] = { ...turns[index], items: change(turns[index].items) };
  return { ...t, turns, last_seq: seq };
}
