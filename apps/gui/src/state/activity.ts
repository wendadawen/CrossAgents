// What each agent is doing and what the human has not seen yet, from the live event stream.
//
// - Latest activity: the newest tool step (`$ cmd`, `✎ file`) or the start of the newest output,
//   shown on sidebar rows while the agent works. Only known for what happened since the page
//   loaded.
// - The running turn (a `Pulse`): when it started, when it last produced something, and its
//   newest items — the sidebar row says how long it has run and what it does now.
// - Unread: a turn that answered *your* message (or ended in an error) while you were not looking
//   at that agent. Turns started by the orchestrator do not count, or every worker step would.
//   Kept in localStorage; opening the agent clears it.
// - Viewing: the agents open in a pane right now (one, or two side by side).
// - Output speed: the running turn's cumulative output tokens as `agent.usage` reported them,
//   with when, so a row can say `42 tok/s` (lib/tokenRate.ts). Empty for a driver that reports
//   no token counts; a new turn starts over.

import { useSyncExternalStore } from "react";
import type { DeliveryStatus } from "@bindings/DeliveryStatus";
import type { Transcript } from "@bindings/Transcript";
import type { TranscriptItem } from "@bindings/TranscriptItem";
import { onAgentsLoaded } from "./hub.ts";
import { api } from "../api.ts";
import { onHubEvent } from "../hubEvents.ts";
import { onHubReset } from "./hubCacheStore.ts";
import { isPerson } from "../lib/conversation.ts";
import { turnsOf } from "../lib/transcriptFold.ts";
import { turnNeedsAttention } from "../lib/delivery.ts";
import { registerHostScoped, scopedStorageKey } from "../lib/hostScope.ts";
import { projectToolObservation, type ToolObservation } from "../lib/toolcall.ts";
import { stepLine } from "../lib/workGroups.ts";
import { addSample, type RateSample } from "../lib/tokenRate.ts";

type Unread = { kind: "done" | "error"; at: string };

/**
 * The turn an agent is in, as the sidebar can see it without its transcript: when the turn
 * started, when it last produced something, and its newest items (enough for `liveActivity`).
 * A turn that began before this page loaded has no `since` — the sidebar then asks the
 * transcript once (liveTurn.tsx `usePulseSeeds`), or shows only what it saw itself.
 */
type Pulse = {
  /** Turn start, ms; absent when this page did not see it start. */
  since?: number;
  messageId?: string;
  lastSeq?: number;
  /** When it last produced something, ms; quiet counts from here (and only this page's time counts). */
  at?: number;
  /** The newest items in order, so the row says what it does now. */
  items: TranscriptItem[];
  /** The turn ended: nothing live to show on its row. */
  over: boolean;
};

const UNREAD_KEY = "crossagents.unread";
const listeners = new Set<() => void>();
const activity = new Map<string, string>();
/** How many items a pulse keeps: `liveActivity` reads the last one, a little history is enough. */
const PULSE_ITEMS = 6;
const pulses = new Map<string, Pulse>();
/** Each running turn's output-token samples (replaced, never mutated, for `useRateSamples`). */
const rates = new Map<string, RateSample[]>();
/**
 * What each session does with messages now, as the hub says it (`agent.delivery_changed` and
 * each transcript): the only source of "忙" outside the conversation itself.
 */
let deliveries = new Map<string, DeliveryStatus>();
const deliverySequence = new Map<string, number>();
// Roster and transcript GETs are live and do not expose an inbox event watermark.
// A conflicting replay on an unseen session requires one coalesced roster refresh.
const pendingDelivery = new Map<string, number>();
let deliveryRefresh: ReturnType<typeof setTimeout> | undefined;
let deliveryEpoch = 0;

function refreshDelivery() {
  if (deliveryRefresh !== undefined) return;
  const epoch = deliveryEpoch;
  deliveryRefresh = setTimeout(() => {
    deliveryRefresh = undefined;
    const requested = new Map(pendingDelivery);
    void api.listAgents().then(({ agents }) => {
      if (epoch !== deliveryEpoch) return;
      for (const agent of agents) {
        const seq = requested.get(agent.id);
        if (seq === undefined || pendingDelivery.get(agent.id) !== seq) continue;
        pendingDelivery.delete(agent.id);
        if (!viewing.includes(agent.id)) noteDelivery(agent.id, agent.delivery, seq);
      }
    }).catch(() => {});
  }, 150);
}
const fromHuman = new Set<string>(); // message ids of messages a person sent
let unread: Record<string, Unread> = load();
let viewing: string[] = [];
let started = false;

function load(): Record<string, Unread> {
  try {
    return typeof localStorage === "undefined"
      ? {}
      : (JSON.parse(localStorage.getItem(scopedStorageKey(UNREAD_KEY)) ?? "{}") ?? {});
  } catch {
    return {};
  }
}

function save() {
  try {
    localStorage.setItem(scopedStorageKey(UNREAD_KEY), JSON.stringify(unread));
  } catch {
    // Storage may be unavailable; unread marks then last for this page only.
  }
}

function changed() {
  listeners.forEach((l) => l());
}

function clearLiveActivity() {
  activity.clear();
  pulses.clear();
  rates.clear();
  deliveries = new Map();
  deliverySequence.clear();
  pendingDelivery.clear();
  clearTimeout(deliveryRefresh);
  deliveryRefresh = undefined;
  deliveryEpoch++;
  fromHuman.clear();
}

registerHostScoped({
  onSwitch: () => {
    clearLiveActivity();
    unread = load();
    changed();
  },
  onRemoved: (hostId) => {
    try {
      localStorage.removeItem(scopedStorageKey(UNREAD_KEY, hostId));
    } catch {
      // Ignore storage cleanup errors.
    }
  },
});

/** Keeps the hub's delivery state for `id`; the transcript and `agent.delivery_changed` both call it. */
export function noteDelivery(id: string, delivery: DeliveryStatus, seq?: number) {
  if (seq !== undefined) {
    if (seq < (deliverySequence.get(id) ?? 0)) return;
    deliverySequence.set(id, seq);
    if ((pendingDelivery.get(id) ?? Infinity) <= seq) pendingDelivery.delete(id);
  }
  const had = deliveries.get(id);
  if (had && had.state === delivery.state && had.queued === delivery.queued) return;
  deliveries = new Map(deliveries).set(id, delivery);
  changed();
}

/** Source of pending and active messages also survives a cold connection or paged reload. */
export function noteTranscriptReceipts(t: Transcript) {
  const active = turnsOf(t).find((turn) => !turn.completed_at);
  if (active) noteTurn(t.agent.id, active.message_id, Date.parse(active.started_at), active.items, active.last_output_at ? Date.parse(active.last_output_at) : undefined, t.last_seq);
  for (const receipt of t.messages) {
    if (isPerson(receipt.from) && !receipt.withdrawn && (t.pending.includes(receipt.message_id) || active?.message_id === receipt.message_id)) {
      fromHuman.add(receipt.message_id);
    }
  }
}

/** Immutable delivery snapshot, shared by all conversation rows. */
export function deliverySnapshot(): ReadonlyMap<string, DeliveryStatus> {
  return deliveries;
}

/** The hub's delivery state for a session, live. */
export function useDelivery(id: string): DeliveryStatus | undefined {
  return useSyncExternalStore(subscribe, () => deliveries.get(id));
}

/**
 * Whether a finished turn needs the person: it failed, or the hub lost it. A cancel was the
 * person's own doing and stays quiet. The decision
 * is in lib/delivery.ts, pure and tested.
 */

function firstLine(text: string): string {
  const line = text.trim().split("\n").find((l) => l.trim()) ?? "";
  return line.length > 80 ? line.slice(0, 80) + "…" : line;
}

/** The pulse so far, now at `ts` and moving again; a new turn keeps only its start. */
function moved(id: string, ts: number): Pulse {
  const p = pulses.get(id);
  return { ...(p?.since === undefined ? {} : { since: p.since }), messageId: p?.messageId, lastSeq: p?.lastSeq, at: ts, items: p?.items ?? [], over: false };
}

function push(id: string, ts: number, item: TranscriptItem) {
  const p = moved(id, ts);
  pulses.set(id, { ...p, items: [...p.items, item].slice(-PULSE_ITEMS) });
}

function observeCall(event: ToolObservation, ts: number, seq: number) {
  const pulse = pulses.get(event.id);
  if (!pulse || pulse.over || pulse.messageId !== event.key.message_id || seq <= (pulse.lastSeq ?? 0)) return;
  const projected = projectToolObservation(pulse.items, event);
  if (!projected || projected === "gap") return;
  const items = projected.items.slice(-PULSE_ITEMS).map(item => {
    if (item.type !== "tool_call") return item;
    const output = item.output?.slice(-4000);
    return output === item.output ? item : { ...item, output };
  });
  activity.set(event.id, stepLine(projected.call));
  pulses.set(event.id, { ...pulse, at: Math.max(pulse.at ?? ts, ts), lastSeq: seq, items });
  changed();
}

/** Starts following the event stream; idempotent. */
export function startActivity() {
  if (started) return;
  started = true;
  onHubReset(() => {
    clearLiveActivity();
    changed();
  });
  onAgentsLoaded((agents, seq) => {
    for (const agent of agents) noteDelivery(agent.id, agent.delivery, seq);
  });
  onHubEvent((e) => {
    switch (e.type) {
      case "agent.input":
        if (isPerson(e.data.from)) fromHuman.add(e.data.message_id);
        return;
      case "agent.delivery_changed": {
        const { id, delivery } = e.data;
        if (e.seq <= (deliverySequence.get(id) ?? 0)) return;
        if (!e.data.pending) {
          pendingDelivery.set(id, e.seq);
          if (!viewing.includes(id)) refreshDelivery();
          return;
        }
        const had = deliveries.get(id);
        if (!had) { noteDelivery(id, delivery, e.seq); return; }
        if (had.state === delivery.state && had.queued === delivery.queued) {
          pendingDelivery.delete(id);
          noteDelivery(id, delivery, e.seq);
          return;
        }
        pendingDelivery.set(id, e.seq);
        if (!viewing.includes(id)) refreshDelivery();
        return;
      }
      case "agent.tool_observed":
        return observeCall(e.data, Date.parse(e.ts), e.seq);
      case "agent.output": {
        const id = e.data.id;
        const ts = Date.parse(e.ts);
        if (e.data.stream === "text" && e.data.text.trim()) activity.set(id, firstLine(e.data.text));
        // Consecutive output of one stream is one item, as the transcript keeps it.
        const p = moved(id, ts);
        const last = p.items[p.items.length - 1];
        const items =
          last?.type === "output" && last.stream === e.data.stream
            ? [...p.items.slice(0, -1), { ...last, text: last.text + e.data.text }]
            : [...p.items, { type: "output" as const, stream: e.data.stream, text: e.data.text }];
        pulses.set(id, { ...p, items: items.slice(-PULSE_ITEMS) });
        return changed();
      }
      // Approval receipts are independent of turn progress. Pending questions are projected by the Hub.
      case "agent.permission":
      case "agent.approval_resolved":
      case "agent.approval_delivered":
        return;
      case "agent.warning":
        push(e.data.id, Date.parse(e.ts), { type: "warning", message: e.data.message });
        return changed();
      case "agent.turn_started":
        pulses.set(e.data.id, { messageId: e.data.message_id, lastSeq: e.seq, since: Date.parse(e.ts), at: Date.parse(e.ts), items: [], over: false });
        rates.delete(e.data.id);
        return changed();
      case "agent.usage": {
        const tokens = e.data.tokens;
        if (!tokens) return;
        // `reasoning_output` is part of `output` already (crates/core/src/driver.rs TokenUsage).
        rates.set(e.data.id, addSample(rates.get(e.data.id) ?? [], Date.parse(e.ts), tokens.output));
        return changed();
      }
      case "agent.input_withdrawn":
        fromHuman.delete(e.data.message_id);
        return;
      case "agent.turn_completed": {
        const { id, message_id, stop_reason } = e.data;
        const p = pulses.get(id);
        if (p && !p.over && (!p.messageId || p.messageId === message_id)) pulses.set(id, { ...p, over: true });
        rates.delete(id);
        const mine = fromHuman.delete(message_id);
        // An interrupted (or failed) turn needs someone to decide whether to run it again. A
        // turn the person cancelled does not: they asked for it.
        if (viewing.includes(id) || (!mine && !turnNeedsAttention(stop_reason))) return changed();
        unread = { ...unread, [id]: { kind: turnNeedsAttention(stop_reason) ? "error" : "done", at: e.ts } };
        save();
        return changed();
      }
      case "agent.error":
        push(e.data.id, Date.parse(e.ts), { type: "error", message: e.data.message });
        return changed();
      case "agent.removed": {
        const hadActivity = activity.delete(e.data.id);
        const hadPulse = pulses.delete(e.data.id);
        const hadRates = rates.delete(e.data.id);
        const hadDelivery = deliveries.has(e.data.id);
        if (hadDelivery) {
          deliveries = new Map(deliveries);
          deliveries.delete(e.data.id);
        }
        deliverySequence.delete(e.data.id);
        pendingDelivery.delete(e.data.id);
        if (unread[e.data.id]) {
          markSeen(e.data.id);
        } else if (hadActivity || hadPulse || hadRates || hadDelivery) {
          changed();
        }
        return;
      }
    }
  });
}

function markSeen(agentId: string) {
  if (!unread[agentId]) return;
  const { [agentId]: _, ...rest } = unread;
  unread = rest;
  save();
  changed();
}

/** Registers an open pane's agent; returns the cleanup. */
export function view(agentId: string): () => void {
  viewing = [...viewing, agentId];
  markSeen(agentId);
  changed();
  return () => {
    const i = viewing.indexOf(agentId);
    if (i >= 0) viewing = [...viewing.slice(0, i), ...viewing.slice(i + 1)];
    if (!viewing.includes(agentId) && pendingDelivery.has(agentId)) refreshDelivery();
    changed();
  };
}

function subscribe(l: () => void) {
  listeners.add(l);
  return () => listeners.delete(l);
}

export const useActivity = (agentId: string) => useSyncExternalStore(subscribe, () => activity.get(agentId));
/** The agent's running turn as this page has seen it (see `Pulse`). */
export const usePulse = (agentId: string) => useSyncExternalStore(subscribe, () => pulses.get(agentId));
/** The running turn's output-token samples, for `tokenRate`; undefined when none were reported. */
export const useRateSamples = (agentId: string | undefined) =>
  useSyncExternalStore(subscribe, () => (agentId ? rates.get(agentId) : undefined));
/** Whether this page knows a turn's start, so a row can show its elapsed time. */
export const pulseKnown = (agentId: string) => {
  const p = pulses.get(agentId);
  return !!p && !p.over && p.since !== undefined;
};

/**
 * What an open session's transcript says about its running turn, for the sidebar: the turn's
 * start and the items they share. A pulse the stream has already moved keeps its quiet clock
 * (only time on this page counts); otherwise quiet starts now. A pulse the stream already knows
 * the start of is left alone.
 */
export function noteTurn(agentId: string, messageId: string, since: number, items: TranscriptItem[], lastOutputAt?: number, lastSeq?: number) {
  const p = pulses.get(agentId);
  if (p && (p.over || p.messageId === messageId && p.since !== undefined)) return;
  const baseline = lastOutputAt !== undefined && Number.isFinite(lastOutputAt) ? lastOutputAt : since;
  pulses.set(agentId, { since, messageId, lastSeq, at: p?.at ?? baseline, items: items.slice(-PULSE_ITEMS), over: false });
  changed();
}

export function subscribeActivity(l: () => void): () => void {
  return subscribe(l);
}

export const useUnread = () => useSyncExternalStore(subscribe, () => unread);
