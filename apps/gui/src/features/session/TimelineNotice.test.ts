import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { groupTimelineNotices, type NoticeEntry } from "./TimelineNoticeModel.ts";

const source = (name: string) => readFileSync(new URL(name, import.meta.url), "utf8");
const conflict = "conflict: 防国内 IP 直连保护已拦截：当前检测到 vm2api 的真实出口 IP 为 2408:840d:d50:c9d:4165:ad12:9b9b:84c3（中国大陆），为防止账号风险已阻止启动 codex。请前往「设置 → 代理」配置海外代理，或关闭 codex 的防国内 IP 保护。";
const longMessage = `https://example.invalid/${"x".repeat(220)}\ncommand --argument=${"Y".repeat(300)}`;

test("the dock does not repeat a historical failure or constrain errors to a nowrap line", () => {
  assert.doesNotMatch(source("./SessionDock.tsx"), /transcriptError|transcriptExit|errorBarMono/);
  assert.doesNotMatch(source("./SessionPage.tsx"), /transcriptError|transcriptExit/);
  assert.match(source("./ConversationStream.tsx"), /groupTimelineNotices\(byTime\(visible, shownNotes\)\)/);
  assert.match(source("./TurnItem.tsx"), /<SessionError message=\{item.message\}/);
  assert.doesNotMatch(source("./Session.module.css"), /\.timelineNotice\b|\.errorBarMono\b/);
});

test("only adjacent errors of the same cause share a card, preserving all event identities and diagnostics", () => {
  const notice = (seq: number, message: string, level: NoticeEntry["level"] = "error"): NoticeEntry => ({
    kind: "notice", id: `notice-${seq}`, seq, at: `2026-12-04T11:0${seq}:00Z`, level, message,
  });
  const first = notice(1, conflict);
  const second = notice(2, conflict.replace("vm2api", "other"));
  const warning = notice(3, "warning", "warning");
  const later = notice(4, conflict);
  const unknown = notice(5, longMessage);
  const different = notice(6, longMessage + "!");
  const groups = groupTimelineNotices([first, second, warning, later, unknown, different]);
  assert.deepEqual(groups, [{item: first, attempts: [first, second]}, {item: warning}, {item: later}, {item: unknown}, {item: different}]);
});
