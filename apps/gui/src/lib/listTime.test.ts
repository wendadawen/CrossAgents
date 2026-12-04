import { test } from "node:test";
import assert from "node:assert/strict";
import { compareInstants, listTime, listTimeTitle } from "./listTime.ts";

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

test("client time zone determines the clock and calendar day, including DST", () => {
  const previous = process.env.TZ;
  try {
    process.env.TZ = "Asia/Shanghai";
    assert.equal(listTime("2026-11-29T16:17:00Z", new Date("2026-11-29T17:00:00Z")), "00:17");
    assert.match(listTimeTitle("2026-11-29T16:17:00Z"), /00:17:00/);
    assert.equal(listTime("2026-11-29T15:59:00Z", new Date("2026-11-29T17:00:00Z")), "昨天");
    process.env.TZ = "America/Los_Angeles";
    assert.equal(listTime("2026-11-29T16:17:00Z", new Date("2026-11-29T17:00:00Z")), "08:17");
    assert.match(listTimeTitle("2026-11-29T16:17:00Z"), /08:17:00/);
    assert.equal(listTime("2026-03-08T07:59:00Z", new Date("2026-03-09T06:59:00Z")), "昨天");
    assert.equal(listTime("2026-03-09T06:59:00Z", new Date("2026-03-09T07:01:00Z")), "昨天");
  } finally {
    if (previous === undefined) delete process.env.TZ;
    else process.env.TZ = previous;
  }
});

test("activity timestamps stay ordered to the Hub clock precision", () => {
  assert.ok(compareInstants("2026-11-29T16:17:00.000001Z", "2026-11-29T16:17:00Z") > 0);
  assert.ok(compareInstants("2026-11-29T16:17:00.123456789Z", "2026-11-29T16:17:00.123456788Z") > 0);
  assert.equal(compareInstants("2026-11-29T16:17:00Z", "2026-11-30T00:17:00+08:00"), 0);
});
