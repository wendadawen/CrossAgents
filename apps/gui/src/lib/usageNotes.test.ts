import assert from "node:assert/strict";
import { test } from "node:test";
import { localizeUsageNote, splitUsageNotes } from "./usageNotes.ts";

test("translates legacy English hub notes to concise Chinese", () => {
  const req = localizeUsageNote(
    "Per request: every model call counts on the day it was made, in this machine's local time zone (UTC+08:00); turns counts the calls and max_request is the largest one's input plus output.",
  );
  assert.equal(req.kind, "info");
  assert.equal(req.text, "按单次请求统计（UTC+08:00），每次调用计入当天。");

  const sess = localizeUsageNote(
    "Per session: at least one source's logs do not time every model call, so each session counts on the day it started.",
  );
  assert.equal(sess.kind, "info");
  assert.match(sess.text, /按会话开始日统计/);

  const cost = localizeUsageNote(
    "Costs use a built-in USD price table per million tokens, matched by model id prefix; cache writes count as new input.",
  );
  assert.equal(cost.kind, "info");
  assert.match(cost.text, /API 等价按公开单价估算/);

  const unpriced = localizeUsageNote("2 model(s) have no known price: their tokens are counted.");
  assert.equal(unpriced.text, "2 个模型暂无公开单价，仅统计 Token。");

  const failed = localizeUsageNote("1 source(s) could not be read and are left out of the figures.");
  assert.equal(failed.kind, "warning");
  assert.equal(failed.text, "1 个来源读取失败，未计入统计。");

  const empty = localizeUsageNote("No model call was recorded in this window.");
  assert.equal(empty.text, "当前时间范围内暂无调用记录。");
});

test("splitUsageNotes separates routine methodology from source warnings", () => {
  const result = splitUsageNotes([
    "按单次请求统计（UTC+08:00），每次调用计入当天。",
    "1 个来源读取失败，未计入统计。",
  ]);
  assert.deepEqual(result.info, ["按单次请求统计（UTC+08:00），每次调用计入当天。"]);
  assert.deepEqual(result.warnings, ["1 个来源读取失败，未计入统计。"]);
});
