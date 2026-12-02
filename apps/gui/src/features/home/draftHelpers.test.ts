import assert from "node:assert/strict";
import { test } from "node:test";
import { deliverInitialChat, restoreDraftHeld } from "./draftHelpers.ts";

test("restoreDraftHeld is idempotent across React 19 StrictMode double-mount when kept ref is preserved", () => {
  const kept = { held: [{ key: 1, name: "a.png" }] };
  let restored: Array<{ key: number; name: string }> = [];
  const restore = (files: Array<{ key: number; name: string }>) => {
    restored = files;
  };

  assert.equal(restoreDraftHeld(kept, restore), 1);
  assert.equal(restored.length, 1);

  // StrictMode simulated second mount effect run: kept is not wiped, so attachments survive.
  assert.equal(restoreDraftHeld(kept, restore), 1);
  assert.deepEqual(restored, kept.held);
});

test("deliverInitialChat propagates send errors, runs onFailure cleanup, and preserves draft", async () => {
  let cleared = false;
  let rolledBack = 0;
  await assert.rejects(
    () =>
      deliverInitialChat({
        send: async () => {
          throw new Error("attachment too large");
        },
        onSuccess: () => {
          cleared = true;
        },
        onFailure: async () => {
          rolledBack++;
        },
      }),
    /attachment too large/,
  );
  assert.equal(cleared, false);
  assert.equal(rolledBack, 1);

  // Cleanup failure must not mask the original send error
  await assert.rejects(
    () =>
      deliverInitialChat({
        send: async () => {
          throw new Error("network down");
        },
        onSuccess: () => {
          cleared = true;
        },
        onFailure: async () => {
          throw new Error("delete failed");
        },
      }),
    /network down/,
  );
  assert.equal(cleared, false);

  await deliverInitialChat({
    send: async () => {},
    onSuccess: () => {
      cleared = true;
    },
    onFailure: async () => {
      rolledBack++;
    },
  });
  assert.equal(cleared, true);
  assert.equal(rolledBack, 1);
});
