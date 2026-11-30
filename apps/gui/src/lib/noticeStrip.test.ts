import assert from "node:assert/strict";
import { test } from "node:test";
import { cardTitle, parseNotices, stripLine, summarize } from "./noticeStrip.ts";

const digest = [
  "CrossAgents notices (things you asked to hear about):",
  "To handle:",
  "- [decide] Reminder (r1): check the build",
  "- [run_done] all tasks ended",
  "Since last time:",
  "- [silent] worker moved",
  "",
].join("\n");

test("a digest reads as one item per line, with its class and the hub's words kept", () => {
  const items = parseNotices(digest);
  assert.deepEqual(
    items.map((i) => [i.cls, i.line]),
    [
      ["decide", "Reminder (r1): check the build"],
      ["run_done", "all tasks ended"],
      ["silent", "worker moved"],
    ],
  );
  assert.equal(items[0].summary, "提醒：check the build");
  assert.equal(items[1].summary, "这一轮的任务都结束了");
  assert.equal(items[2].summary, "有新进展");
});

test("a plain notice message is one item; an empty one is none", () => {
  const items = parseNotices("No answer to your question q1 in time; go ahead with the default: 跳过");
  assert.equal(items.length, 1);
  assert.equal(items[0].cls, undefined);
  assert.equal(items[0].summary, "问题没人及时回答，按默认继续");
  assert.deepEqual(parseNotices("  "), []);
});

test("the strip says how many, and stands out only when one asks for a decision", () => {
  assert.deepEqual(stripLine(parseNotices(digest)), { text: "系统通知 3 条 · 1 条要处理", hot: true });
  const quiet = parseNotices("CrossAgents notices (things you asked to hear about):\nSince last time:\n- [silent] a\n- [batch] b\n");
  assert.deepEqual(stripLine(quiet), { text: "系统通知 2 条", hot: false });
  assert.equal(cardTitle(quiet), "系统通知 · 2 条");
});

test("known shapes read in Chinese, with the task's key", () => {
  assert.equal(summarize("#a is reported done, but nothing verified it: no checks. Decide: …", "decide"), "#a 报告做完了，但没有检查通过");
  assert.equal(summarize("#b has gone back to Rex 3 times already; the hub stops here", "decide"), "#b 已退回 3 次，不再自动处理");
  assert.equal(summarize("Run continuation 2/5: stalled. First re-read …", "decide"), "自动推进第 2/5 次");
  assert.equal(summarize("The run has used 80% of its token budget.", "decide"), "预算已用 80%");
  assert.equal(summarize("Not landed: main moved and conflicts.", "decide"), "没合并：和主分支有冲突");
  assert.equal(summarize("Reminder (r2): x — the wait was cut to 7 days: what you were waiting for did not happen.", "decide"), "等的事没发生，提醒到期：x");
});

test("an unknown English line falls back to its class; Chinese is kept as it came, cut short", () => {
  assert.equal(summarize("#c something new", "decide"), "#c 有一件事要决定");
  assert.equal(summarize("whatever", "unblock"), "有任务可以放行");
  assert.equal(summarize("whatever"), "系统消息");
  assert.equal(summarize("「登录」任务等你确认"), "「登录」任务等你确认");
  assert.equal(summarize("长".repeat(50)).length, 41);
});
