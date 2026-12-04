import assert from "node:assert/strict";
import { test } from "node:test";
import type { HumanItem } from "@bindings/HumanItem";
import { RECENT_MS, lookupQuestion, pending } from "./questionRoute.ts";

const now = Date.parse("2026-11-01T12:00:00Z");
const human = (id: string, extra: Partial<HumanItem> = {}): HumanItem => ({
  id, from: "leo", kind: "question", status: "open", text: `Question ${id}`,
  run_id: null, task_id: null, detail: null, options: [], default: null, timeout_at: null,
  answer: null, answered_at: null, action: null, created_at: "2026-11-01T10:00:00Z", ...extra,
} as HumanItem);

test("pending keeps open items and only recent defaults", () => {
  const items = [
    human("open"),
    human("answered", { status: "answered", answered_at: "2026-11-01T11:00:00Z" }),
    human("recent", { status: "defaulted", answered_at: new Date(now - RECENT_MS + 60_000).toISOString() }),
    human("old", { status: "defaulted", answered_at: new Date(now - RECENT_MS - 60_000).toISOString() }),
  ];
  assert.deepEqual(pending(items, now).map((i) => i.id), ["open", "recent"]);
});

test("an open todo is found even when its link key differs from item.from", () => {
  const items = [human("q1", { from: "agent-7" })];
  assert.equal(lookupQuestion({ id: "q1", items, loading: false, now }), "open");
});

test("an open item in a session's list is open, not missing", () => {
  const items = [human("a"), human("b", { from: "other" })];
  assert.equal(lookupQuestion({ id: "b", items, loading: false, now }), "open");
});

test("a handled item says handled, not missing", () => {
  const items = [human("q", { status: "answered", answered_at: "2026-11-01T11:59:00Z" })];
  assert.equal(lookupQuestion({ id: "q", items, loading: false, now }), "handled");
  const dismissed = [human("n", { kind: "notice", status: "dismissed" })];
  assert.equal(lookupQuestion({ id: "n", items: dismissed, loading: false, now }), "handled");
});

test("a default older than a day is handled, not missing", () => {
  const items = [human("q", { status: "defaulted", answered_at: new Date(now - RECENT_MS - 1000).toISOString() })];
  assert.equal(lookupQuestion({ id: "q", items, loading: false, now }), "handled");
});

test("an item the list does not have is missing", () => {
  assert.equal(lookupQuestion({ id: "gone", items: [human("q")], loading: false, now }), "missing");
  assert.equal(lookupQuestion({ id: "gone", items: [], loading: false, now }), "missing");
});

test("before the list arrives it is loading, not missing", () => {
  assert.equal(lookupQuestion({ id: "q", items: undefined, loading: false, now }), "loading");
  assert.equal(lookupQuestion({ id: "q", items: undefined, loading: true, now }), "loading");
  assert.equal(lookupQuestion({ id: "q", items: [], loading: true, now }), "loading");
});

test("a failed read is reported as failed, not missing", () => {
  assert.equal(lookupQuestion({ id: "q", items: undefined, loading: false, error: "连接断开", now }), "failed");
});

test("no id in the link means nothing to look up", () => {
  assert.equal(lookupQuestion({ id: undefined, items: [human("q")], loading: false, now }), "none");
  assert.equal(lookupQuestion({ id: "", items: [human("q")], loading: false, now }), "none");
});

test("an expired approval is terminal and cannot appear as a changeable default", () => {
  const items = [
    human("approval", { action: "approval", status: "defaulted", answered_at: new Date(now - 1000).toISOString() }),
    human("question", { status: "defaulted", answered_at: new Date(now - 1000).toISOString() }),
    human("pending-approval", { action: "approval" }),
  ];
  assert.deepEqual(pending(items, now).map(item => item.id), ["pending-approval", "question"]);
  assert.equal(lookupQuestion({ id: "approval", items, loading: false, now }), "handled");
});
