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
import type { Transcript } from "@bindings/Transcript";
import type { TranscriptItem } from "@bindings/TranscriptItem";
import { onAgentsLoaded } from "./hub.ts";
import { onHubEvent } from "../hubEvents.ts";
import { onHubReset } from "./hubCacheStore.ts";
import { isPerson } from "../lib/conversation.ts";
import { turnsOf } from "../lib/transcriptFold.ts";
import { turnNeedsAttention } from "../lib/delivery.ts";
import { registerHostScoped, scopedStorageKey } from "../lib/hostScope.ts";
import { projectToolObservation, type ToolObservation } from "../lib/toolcallObservation.ts";
import { stepLine } from "../lib/workGroups.ts";
import { addSample, type RateSample } from "../lib/tokenRate.ts";
import { noteDelivery, observeDelivery, refreshUnviewedDelivery, removeDelivery, resetDelivery } from "./activityDelivery.ts";
import { activityChanged as changed, subscribeActivity } from "./activitySubscription.ts";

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
const activity = new Map<string, string>();
/** How many items a pulse keeps: `liveActivity` reads the last one, a little history is enough. */
const PULSE_ITEMS = 6;
const pulses = new Map<string, Pulse>();
/** Each running turn's output-token samples (replaced, never mutated, for `useRateSamples`). */
const rates = new Map<string, RateSample[]>();
const fromHuman = new Set<string>(); // message ids of messages a person sent
let unread: Record<string, Unread> = load();
let viewing: string[] = [];
const isViewing = (id: string) => viewing.includes(id);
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

function clearLiveActivity() {
  activity.clear();
  pulses.clear();
  rates.clear();
  resetDelivery();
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
      case "agent.delivery_changed":
        return observeDelivery(e, isViewing);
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
        const hadDelivery = removeDelivery(e.data.id);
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
    refreshUnviewedDelivery(agentId, isViewing);
    changed();
  };
}

export const useActivity = (agentId: string) => useSyncExternalStore(subscribeActivity, () => activity.get(agentId));
/** The agent's running turn as this page has seen it (see `Pulse`). */
export const usePulse = (agentId: string) => useSyncExternalStore(subscribeActivity, () => pulses.get(agentId));
/** The running turn's output-token samples, for `tokenRate`; undefined when none were reported. */
export const useRateSamples = (agentId: string | undefined) =>
  useSyncExternalStore(subscribeActivity, () => (agentId ? rates.get(agentId) : undefined));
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

export const useUnread = () => useSyncExternalStore(subscribeActivity, () => unread);
