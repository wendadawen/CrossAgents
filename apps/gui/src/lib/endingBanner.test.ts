import assert from "node:assert/strict";
import { test } from "node:test";

import { lastPersonSentAt, readFolded, roundEndTitle, shouldFold, writeFolded, type FoldStore } from "./endingBanner.ts";

const idle = { working: false };
const at = (iso: string) => ({ working: false, personSentAt: iso });

test("the round's title says which round and whether it is still closing", () => {
  assert.equal(roundEndTitle(3, false), "第 3 轮做完了");
  assert.equal(roundEndTitle(3, true), "第 3 轮在收尾");
  assert.equal(roundEndTitle(0, false), "做完了");
  assert.equal(roundEndTitle(0, true), "在收尾");
});

test("a completed round folds once the person has written after it last changed", () => {
  const updatedAt = "2026-11-29T10:00:00Z";
  assert.equal(shouldFold({ status: "completed", updatedAt, activity: at("2026-11-29T10:05:00Z") }), true);
  assert.equal(shouldFold({ status: "completed", updatedAt, activity: at("2026-11-29T09:59:00Z") }), false);
  assert.equal(shouldFold({ status: "completed", updatedAt, activity: at(updatedAt) }), false);
});

test("a completed round folds while the lead is working, even with no new message", () => {
  assert.equal(shouldFold({ status: "completed", updatedAt: "2026-11-29T10:00:00Z", activity: { working: true } }), true);
});

test("a round that is not completed never folds", () => {
  const updatedAt = "2026-11-29T10:00:00Z";
  const busy = { working: true, personSentAt: "2026-11-29T11:00:00Z" };
  for (const status of ["running", "paused", "planning", "awaiting_approval", "failed", "cancelled"] as const) {
    assert.equal(shouldFold({ status, updatedAt, activity: busy }), false, status);
  }
  assert.equal(shouldFold({ status: "running", updatedAt, activity: idle }), false);
});

test("the last person message is found, skipping agent, notice and withdrawn turns", () => {
  assert.equal(lastPersonSentAt([]), undefined);
  assert.equal(
    lastPersonSentAt([
      { sent_at: "1", from: { kind: "human" } },
      { sent_at: "2", from: { kind: "agent" } },
      { sent_at: "3", from: null },
      { sent_at: "4", from: { kind: "notice" } },
      { sent_at: "5", from: { kind: "human" }, withdrawn: true },
    ]),
    "3",
  );
  assert.equal(lastPersonSentAt([{ sent_at: "9", from: { kind: "orchestrator" } }]), undefined);
});

test("a folded line is remembered per run, and a missing or throwing store is harmless", () => {
  const map = new Map<string, string>();
  const store: FoldStore = { getItem: (k) => map.get(k) ?? null, setItem: (k, v) => void map.set(k, v) };
  assert.equal(readFolded("run-a", store), false);
  writeFolded("run-a", true, store);
  assert.equal(readFolded("run-a", store), true);
  assert.equal(readFolded("run-b", store), false);
  writeFolded("run-a", false, store);
  assert.equal(readFolded("run-a", store), false);

  const broken: FoldStore = {
    getItem: () => {
      throw new Error("blocked");
    },
    setItem: () => {
      throw new Error("blocked");
    },
  };
  assert.equal(readFolded("run-a", broken), false);
  assert.doesNotThrow(() => writeFolded("run-a", true, broken));
  assert.equal(readFolded("run-a", null), false);
});
