// Render the Hub's durable continuation checkpoint and re-arm exhausted wakeups.
// Pure helpers are covered by continuation.test.ts.

import type { Run } from "@bindings/Run";
import type { UpdateRunPolicyRequest } from "@bindings/UpdateRunPolicyRequest";
import { t } from "./i18n.ts";

/** What a new work group asks the hub for (the hub's own ContinuationUpdate defaults). */
export const DEFAULT_MAX_ATTEMPTS = 3;
export const DEFAULT_INTERVAL_SECONDS = 60;

/** The body that only hands the allowance out again: attempts to zero, policy untouched. */
export function resetBody(): UpdateRunPolicyRequest {
  return { reset_attempts: true };
}

/** Whether the open round was deliberately kept for further discussion. */
export const isWaitingForUser = (run: Run) =>
  (run.status === "planning" || run.status === "running") && run.continuation?.phase === "waiting_user";

/** Whether there is an allowance to hand out again. */
export const canReset = (run: Run) => !!run.continuation && !isWaitingForUser(run) && run.continuation.phase !== "disabled";

/** Whether the run's wakeups ran out — the state the person opens the page for. */
export const isExhausted = (run: Run) => run.continuation?.phase === "exhausted";

/** What to show when a change of the run's policy is refused: the hub's words, and the level it asked for on a 403. */
export function failureText(status: number, message: string): string {
  return status === 403 ? `${message} ${t("continuation.forbidden")}` : message;
}
