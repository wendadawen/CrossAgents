import assert from "node:assert/strict";
import { test } from "node:test";

import { REPORT_EVERY_MS, afterReport, countingDown, readyText, shouldReport, type Reported } from "./autoUpdate.ts";

test("input is reported at most every few seconds, a change of hold at once", () => {
  let last: Reported = {};
  assert.equal(shouldReport(last, 0, true, false, false), true);
  last = afterReport(last, 0, true, false);
  assert.equal(shouldReport(last, 1_000, true, false, false), false);
  assert.equal(shouldReport(last, REPORT_EVERY_MS, true, false, false), true);
  assert.equal(shouldReport(last, 1_000, false, true, false), true);
  last = afterReport(last, 1_000, false, true);
  assert.equal(last.inputAt, 0, "a hold-only report does not count as input");
  assert.equal(shouldReport(last, 2_000, false, true, false), false);
});

test("while the restart notice counts down, every input goes out so it stops", () => {
  const last = afterReport({}, 0, true, false);
  assert.equal(shouldReport(last, 500, true, false, true), true);
  assert.equal(shouldReport(last, 500, false, false, true), false);
});

test("the banner says when it will install", () => {
  const ready = { state: "ready" as const, current: "1.0.0", version: "1.1.0" };
  assert.equal(readyText(ready), "新版本 v1.1.0 已就绪");
  assert.equal(readyText({ ...ready, auto_install: true }), "新版本 v1.1.0 已就绪，空闲时自动重启安装");
  assert.equal(readyText({ ...ready, auto_install: true, restart_in: 7 }), "v1.1.0 将在 7 秒后重启安装");
  assert.equal(countingDown({ ...ready, restart_in: 0 }), true);
  assert.equal(countingDown(ready), false);
  assert.equal(countingDown(null), false);
});
