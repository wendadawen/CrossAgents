import assert from "node:assert/strict";
import { test } from "node:test";
import { ellipsizeMiddle, freshStartKey, splitFreshStart } from "./freshStart.ts";

const text = "旧版数据已移到 /Users/x/.crossagents-backup-20261130-0900，账号要重新登录";

test("splits the hub's sentence around the backup path", () => {
  const p = splitFreshStart(text);
  assert.equal(p.path, "/Users/x/.crossagents-backup-20261130-0900");
  assert.equal(p.before, "旧版数据已移到 ");
  assert.equal(p.after, "，账号要重新登录");
});

test("a sentence without a path is kept whole", () => {
  assert.deepEqual(splitFreshStart("别的话"), { before: "别的话", path: "", after: "" });
});

test("long paths are cut in the middle, short ones stay", () => {
  assert.equal(ellipsizeMiddle("/a/b"), "/a/b");
  const long = "/Users/someone/very/long/directory/name/.crossagents-backup-20261130";
  const cut = ellipsizeMiddle(long, 20);
  assert.equal(cut.length, 20);
  assert.ok(cut.includes("…"));
});

test("the closed key carries the backup path", () => {
  assert.ok(freshStartKey(text).endsWith("20261130-0900"));
});
