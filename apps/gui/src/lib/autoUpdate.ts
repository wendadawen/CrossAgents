// The page's half of installing an update by itself (src-tauri/src/updates.rs `watch_idle`):
// the desktop decides when the person is away from window focus and from what the page tells
// it here — that something was typed, clicked or scrolled, and whether a draft would be lost.
// Pure, so the throttle and the notice text are tested without a page (autoUpdate.test.ts).

import type { UpdateState } from "../bridge";

/** Input is reported at most this often: the desktop waits minutes, not seconds. */
export const REPORT_EVERY_MS = 15_000;

/** What was last sent to the desktop. */
export type Reported = { inputAt?: number; hold?: boolean };

/**
 * Whether to send now. `input`: the person did something. A changed `hold` always goes out;
 * input goes out once per `REPORT_EVERY_MS`, except while the restart notice counts down,
 * when every input goes out at once — it is what stops the countdown.
 */
export function shouldReport(last: Reported, now: number, input: boolean, hold: boolean, countingDown: boolean): boolean {
  if (last.hold !== hold) return true;
  if (!input) return false;
  if (countingDown || last.inputAt === undefined) return true;
  return now - last.inputAt >= REPORT_EVERY_MS;
}

/** The state after a report went out. */
export function afterReport(last: Reported, now: number, input: boolean, hold: boolean): Reported {
  return { inputAt: input ? now : last.inputAt, hold };
}

/** Whether the desktop is counting down to a restart. */
export function countingDown(state: UpdateState | null | undefined): state is Extract<UpdateState, { state: "ready" }> & { restart_in: number } {
  return state?.state === "ready" && typeof state.restart_in === "number";
}

/** The update banner's line for a downloaded update on the desktop. */
export function readyText(state: Extract<UpdateState, { state: "ready" }>): string {
  if (typeof state.restart_in === "number") {
    return `v${state.version} 将在 ${Math.max(0, state.restart_in)} 秒后重启安装`;
  }
  return state.auto_install ? `新版本 v${state.version} 已就绪，空闲时自动重启安装` : `新版本 v${state.version} 已就绪`;
}
