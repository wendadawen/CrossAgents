import assert from "node:assert/strict";
import { test } from "node:test";
import type { Run } from "@bindings/Run";
import type { RunPolicy } from "@bindings/RunPolicy";
import { DEFAULT_POLICY } from "./policy.ts";
import { t } from "./i18n.ts";
import { canReset, failureText, isExhausted, isWaitingForUser, resetBody } from "./continuation.ts";

/** A run with only what these functions read: its policy and its continuation state. */
function runWith(policy: Partial<RunPolicy>, continuation: Run["continuation"] = null): Run {
  return {
    continuation,
    config: { policy: { ...DEFAULT_POLICY, ...policy } },
  } as unknown as Run;
}

const state = (phase: string, attempts = 1): Run["continuation"] =>
  ({ owner: "lead", phase, next_step: "look at it", attempts, next_at: null, last_attempt_at: null, delivery_error: null }) as Run["continuation"];

test("re-arming sends only the reset, leaving the policy as it is", () => {
  const body = resetBody();
  assert.deepEqual(body, { reset_attempts: true });
  assert.equal(body.continuation, undefined);
});

test("a run with no continuation state has no allowance to hand out", () => {
  assert.equal(canReset(runWith({})), false);
  assert.equal(canReset(runWith({ continuation: { max_attempts: 3, interval_seconds: 60 } })), false);
  assert.equal(canReset(runWith({}, state("working"))), true);
  assert.equal(isExhausted(runWith({}, state("exhausted", 3))), true);
  assert.equal(isExhausted(runWith({}, state("working"))), false);
  assert.equal(isExhausted(runWith({})), false);
});

test("a refusal says why, and the hub's words are kept", () => {
  const message = "this credential has the read level; POST /v1/runs/{key}/policy needs write";
  const shown = failureText(403, message);
  assert.ok(shown.startsWith(message));
  assert.ok(shown.includes(t("continuation.forbidden")));
  // Other failures are shown as the hub sent them.
  assert.equal(failureText(400, "say what to change"), "say what to change");
  assert.equal(failureText(0, "unreachable"), "unreachable");
});

test("a deliberate discussion wait is distinct from exhausted wakeups", () => {
  const parked = { ...runWith({}, state("waiting_user", 3)), status: "running" } as Run;
  assert.equal(isWaitingForUser(parked), true);
  assert.equal(isExhausted(parked), false);
  assert.equal(canReset(parked), false);
  assert.equal(isWaitingForUser({ ...parked, status: "completed" }), false);
});
