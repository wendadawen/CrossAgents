// What a desktop notice says when a turn ends: who finished (the Leader of a round, a teammate on
// a task, or a one-person chat) and how. Pure, tested in notify.test.ts; notify.ts sends it.

/** The bits of a run and its tasks this needs (RunDetail has them). */
export type NoticeRun = {
  run: { planner: string; status: string; created_at: string };
  tasks: { key: string; assignee: string | null; reviewer: string | null; status: string; updated_at: string }[];
};

/** Who a session is, for a notice. */
export type NoticeWho =
  | { kind: "leader"; roundDone: boolean }
  | { kind: "teammate"; task?: string }
  | { kind: "solo" };

const LIVE_TASK = ["running", "waiting_answer", "verifying", "retrying", "reviewing"];

/** The ways a turn stops that need the person to look: it failed, was cut off, or refused. */
const TROUBLE = ["error", "interrupted", "refusal"];

/**
 * Who `id` is: the Leader (the planner of a round, or an agent made to plan), a teammate (a
 * session a task was given to, or one made to work for a round), else a one-person chat. A
 * Leader's latest round says whether it has ended; a teammate's task is the live one, else the
 * one it touched last.
 */
export function noticeWho(id: string, role: string | undefined, runs: NoticeRun[]): NoticeWho {
  const led = runs.filter((r) => r.run.planner === id).sort((a, b) => b.run.created_at.localeCompare(a.run.created_at));
  if (led.length > 0) return { kind: "leader", roundDone: led[0].run.status === "completed" };
  if (role === "planner") return { kind: "leader", roundDone: false };
  const tasks = runs
    .flatMap((r) => r.tasks)
    .filter((t) => t.assignee === id || t.reviewer === id)
    .sort((a, b) => Number(LIVE_TASK.includes(b.status)) - Number(LIVE_TASK.includes(a.status)) || b.updated_at.localeCompare(a.updated_at));
  if (tasks.length > 0) return { kind: "teammate", task: tasks[0].key };
  if (role === "reviewer") return { kind: "teammate" };
  return { kind: "solo" };
}

/**
 * The notice for a turn that ended with `stopReason`, or none: a turn the person cancelled
 * needs no word (they know, and they are why it stopped).
 */
export function noticeText(name: string, who: NoticeWho, stopReason: string): { title: string; body: string } | undefined {
  if (stopReason === "cancelled") return undefined;
  const failed = TROUBLE.includes(stopReason);
  const title = who.kind === "leader" ? `Leader · ${name}` : who.kind === "teammate" ? `队员 · ${name}` : name;
  if (failed) return { title, body: "出错了，需要你看一下" };
  switch (who.kind) {
    case "leader":
      return { title, body: who.roundDone ? "这一轮做完了" : "回复完了" };
    case "teammate":
      return { title, body: who.task ? `#${who.task} 跑完了` : "跑完了" };
    case "solo":
      return { title, body: "回复完了" };
  }
}
