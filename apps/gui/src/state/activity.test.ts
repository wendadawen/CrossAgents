import assert from "node:assert/strict";
import { test } from "node:test";
import { hubEventBus } from "../hubEvents.ts";
import { pulseKnown, startActivity } from "./activity.ts";
import { deliverySnapshot, noteDelivery } from "./activityDelivery.ts";
import { subscribeActivity } from "./activitySubscription.ts";

test("agent.removed notifies subscribers whenever per-agent state is deleted even without unread", () => {
  startActivity();
  let notifications = 0;
  const off = subscribeActivity(() => {
    notifications += 1;
  });
  try {
    noteDelivery("a-1", { state: "held", queued: 1 });
    hubEventBus.dispatch(JSON.stringify({
      seq: 10,
      id: "ev-start",
      ts: "2026-12-01T00:00:00Z",
      schema: 1,
      type: "agent.turn_started",
      data: { id: "a-1", message_id: "m-1" },
    }));
    const before = deliverySnapshot();
    assert.equal(before.get("a-1")?.state, "held");
    assert.equal(pulseKnown("a-1"), true);

    const beforeRemove = notifications;
    hubEventBus.dispatch(JSON.stringify({
      seq: 11,
      id: "ev-rem",
      ts: "2026-12-01T00:00:01Z",
      schema: 1,
      type: "agent.removed",
      data: { id: "a-1" },
    }));

    assert.equal(deliverySnapshot().get("a-1"), undefined);
    assert.equal(before.get("a-1")?.state, "held", "Published snapshots must stay immutable");
    assert.equal(pulseKnown("a-1"), false);
    assert.equal(notifications, beforeRemove + 1, "agent.removed must call changed() when state was deleted");

    // Removing an unknown agent with no stored state does not spuriously emit
    const afterClean = notifications;
    hubEventBus.dispatch(JSON.stringify({
      seq: 12,
      id: "ev-rem-none",
      ts: "2026-12-01T00:00:02Z",
      schema: 1,
      type: "agent.removed",
      data: { id: "never-seen" },
    }));
    assert.equal(notifications, afterClean);
  } finally {
    off();
  }
});


test("a late roster or transcript snapshot cannot restore delivery from before a newer event", () => {
  noteDelivery("a-2", { state: "turn", queued: 0 }, 20);
  noteDelivery("a-2", { state: "idle", queued: 0 }, 21);
  noteDelivery("a-2", { state: "turn", queued: 0 }, 20);
  assert.equal(deliverySnapshot().get("a-2")?.state, "idle");
});
