import assert from "node:assert/strict";
import { test } from "node:test";
import type { Run } from "@bindings/Run";
import { DEFAULT_POLICY } from "./policy.ts";
import { awaitsLanding, deliveryTarget, deliveryWord, headWord, runWord, verificationWord } from "./runDelivery.ts";

function makeRun(partial: Partial<Run> = {}): Run {
  return {
    id: "run-1",
    work_id: "work-1",
    origin_chat_id: null,
    title: "Test run",
    request: "Goal",
    continuation: null,
    lead_note: null,
    repo: "/tmp/repo",
    base_branch: "main",
    branch: "ca/run-1",
    planner: "lead-1",
    status: "running",
    created_at: "2026-12-01T00:00:00Z",
    updated_at: "2026-12-01T00:00:00Z",
    plan: [],
    config: {
      team: [],
      worker: "w-1",
      reviewer: null,
      auto_approve: true,
      max_attempts: 3,
      policy: { ...DEFAULT_POLICY, plan_approval: "auto" },
    },
    landed: null,
    summary: null,
    checks: [],
    checks_state: null,
    pending_since: null,
    mode: { lead: "worktree", vcs: "git", owner: "hub", retain: "keep" },
    nothing_to_land: false,
    note: null,
    ...partial,
  };
}

test("runWord, headWord, and awaitsLanding reflect run lifecycle states", () => {
  const awaitingLand = makeRun({ status: "completed", delivery: { state: "pending", target: "main", reference: "round", version: "sha", verification: "unverified" } });
  assert.equal(awaitsLanding(awaitingLand), true);
  assert.equal(runWord(awaitingLand).word, "等你");
  assert.equal(headWord(awaitingLand)?.word, "等你");

  const doneLanded = makeRun({
    status: "completed",
    landed: { mode: "merge", by: "person", reference: "abc123", at: "2026-12-01T00:00:00Z" },
    delivery: { state: "merged", target: "main", reference: "abc123", version: "abc123", verification: "stale" },
  });
  assert.equal(awaitsLanding(doneLanded), false);
  assert.equal(runWord(doneLanded).word, "完成");
  assert.equal(headWord(doneLanded), undefined);

  const failed = makeRun({ ...awaitingLand, status: "failed" });
  assert.equal(awaitsLanding(failed), true);
  assert.equal(runWord(failed).word, "失败");
  assert.match(runWord(failed).detail ?? "", /待合并/);
  const pr = makeRun({ ...doneLanded, delivery: { state: "pr_opened", target: "main", reference: "https://example.test/pull/1", version: "sha", verification: "stale" } });
  assert.equal(awaitsLanding(pr), false);
  assert.equal(deliveryWord(pr), "已创建 PR");
  assert.equal(runWord(pr).detail, "已创建 PR");
  assert.equal(verificationWord(pr), "旧版本有检查记录，当前版本未验证");
  assert.equal(awaitsLanding(makeRun({ status: "completed" })), false);

  const cancelled = makeRun({ status: "cancelled" });
  assert.equal(runWord(cancelled).word, "取消");
  assert.equal(headWord(cancelled), undefined);
});

test("delivery targets and verification describe the actual delivery receipt", () => {
  const run = makeRun({ status: "completed" });
  assert.equal(deliveryTarget(run), "main");
  assert.equal(deliveryWord(run), "交付状态未知");
  assert.equal(verificationWord(run), "当前版本未验证");

  const actual = makeRun({
    ...run,
    delivery: { state: "pending", target: "release", reference: "round", version: "sha", verification: "verified" },
  });
  assert.equal(deliveryTarget(actual), "release");
  assert.equal(deliveryWord(actual), "改动待合并到 release");
  assert.equal(verificationWord(actual), "当前版本已验证");
  assert.equal(headWord(actual)?.detail, "做完了，等你合并到 release");
  assert.equal(awaitsLanding({ ...actual, status: "running" }), false);
  assert.equal(deliveryTarget({ ...actual, delivery: { ...actual.delivery!, target: null } }), "main");
  assert.equal(verificationWord({ ...actual, delivery: { ...actual.delivery!, verification: "failed" } }), "当前版本检查失败");
});
