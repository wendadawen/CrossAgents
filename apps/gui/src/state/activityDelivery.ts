// Project the hub's current message delivery status and reconcile replay with fresh snapshots.
import { useSyncExternalStore } from "react";
import type { DeliveryStatus } from "@bindings/DeliveryStatus";
import { api } from "../api.ts";
import type { HubEvent } from "../hubEvents.ts";
import { activityChanged, subscribeActivity } from "./activitySubscription.ts";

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

function refreshDelivery(isViewing: (id: string) => boolean) {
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
        if (!isViewing(agent.id)) noteDelivery(agent.id, agent.delivery, seq);
      }
    }).catch(() => {});
  }, 150);
}

export function resetDelivery() {
  deliveries = new Map();
  deliverySequence.clear();
  pendingDelivery.clear();
  clearTimeout(deliveryRefresh);
  deliveryRefresh = undefined;
  deliveryEpoch++;
}

export function removeDelivery(id: string): boolean {
  const hadDelivery = deliveries.has(id);
  if (hadDelivery) {
    deliveries = new Map(deliveries);
    deliveries.delete(id);
  }
  deliverySequence.delete(id);
  pendingDelivery.delete(id);
  return hadDelivery;
}

export function refreshUnviewedDelivery(id: string, isViewing: (id: string) => boolean) {
  if (!isViewing(id) && pendingDelivery.has(id)) refreshDelivery(isViewing);
}

export function observeDelivery(event: Extract<HubEvent, { type: "agent.delivery_changed" }>, isViewing: (id: string) => boolean) {
  const { id, delivery } = event.data;
  if (event.seq <= (deliverySequence.get(id) ?? 0)) return;
  if (!event.data.pending) {
    pendingDelivery.set(id, event.seq);
    if (!isViewing(id)) refreshDelivery(isViewing);
    return;
  }
  const had = deliveries.get(id);
  if (!had) { noteDelivery(id, delivery, event.seq); return; }
  if (had.state === delivery.state && had.queued === delivery.queued) {
    pendingDelivery.delete(id);
    noteDelivery(id, delivery, event.seq);
    return;
  }
  pendingDelivery.set(id, event.seq);
  if (!isViewing(id)) refreshDelivery(isViewing);
}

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
  activityChanged();
}

/** Immutable delivery snapshot, shared by all conversation rows. */
export function deliverySnapshot(): ReadonlyMap<string, DeliveryStatus> {
  return deliveries;
}

/** The hub's delivery state for a session, live. */
export function useDelivery(id: string): DeliveryStatus | undefined {
  return useSyncExternalStore(subscribeActivity, () => deliveries.get(id));
}
