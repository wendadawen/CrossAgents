import { test } from "node:test";
import assert from "node:assert/strict";
import { listTime } from "./listTime.ts";

const now = new Date(2026, 10, 29, 15, 0); // Sunday 2026-11-29 15:00, local time

test("today shows the clock time", () => {
  assert.equal(listTime(new Date(2026, 10, 29, 9, 5).toISOString(), now), "09:05");
});

test("yesterday, this week, older", () => {
  assert.equal(listTime(new Date(2026, 10, 28, 23, 0).toISOString(), now), "昨天");
  assert.equal(listTime(new Date(2026, 10, 25, 10, 0).toISOString(), now), "周三");
  assert.equal(listTime(new Date(2026, 10, 2, 10, 0).toISOString(), now), "11-02");
  assert.equal(listTime(new Date(2025, 0, 3, 10, 0).toISOString(), now), "2025-01-03");
});

test("an unreadable time shows nothing", () => {
  assert.equal(listTime("not a date", now), "");
});
