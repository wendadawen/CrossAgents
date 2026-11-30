// What the 后台 tab shows: only what belongs to the conversation in front (an agent's own
// reminders and watches, the tasks it is doing under verification). On a run's page, with no
// conversation followed, the run's items. Nothing from another conversation. Pure; tested in
// backgroundScope.test.ts.

import type { BackgroundResponse } from "@bindings/BackgroundResponse";

export type BackgroundScope = { agent?: string; run?: string };

/** The board cut down to `scope`; with no scope at all (nothing in front) it is left whole. */
export function scopedBackground(bg: BackgroundResponse, scope: BackgroundScope): BackgroundResponse {
  if (!scope.agent && !scope.run) return bg;
  const mine = (id: string | null | undefined) => !!scope.agent && id === scope.agent;
  const inRun = (run: string | null) => !scope.agent && !!scope.run && run === scope.run;
  return {
    ...bg,
    reminders: bg.reminders.filter((r) => mine(r.reminder.owner) || inRun(r.run_id)),
    watches: bg.watches.filter((w) => mine(w.watch.owner) || inRun(w.run_id)),
    verifying: bg.verifying.filter((v) => mine(v.assignee) || inRun(v.run_id)),
  };
}
