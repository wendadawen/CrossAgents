// Live turn progress, activity labels, quiet detection, and duration formatting.
import type { TranscriptItem } from "@bindings/TranscriptItem";
import { toolPresentation, toolRunning } from "./toolcall.ts";
import { toolKeyString } from "./toolcallObservation.ts";
import { tailLines } from "./diff.ts";
import { stepCategory, stepLine } from "./workGroups.ts";

/** What a running turn is doing now, for its live status line. */
export function liveActivity(items: TranscriptItem[]): string {
  const last = items[items.length - 1];
  if (!last) return "思考中";
  if (last.type === "output") return last.stream === "thought" ? "推理中" : "回复中";
  if (last.type === "error" || last.type === "warning" || last.type === "permission" || last.type === "steer") return "工作中";
  if (!toolRunning(last)) return "工作中";
  switch (stepCategory(last)) {
    case "command":
      return "运行命令";
    case "edit":
      return "修改文件";
    case "read":
      return "读取文件";
    case "search":
      return "搜索";
    case "thought":
      return "推理中";
    default:
      return "调用工具";
  }
}

/** After this long with nothing new, a running turn is called quiet: it may be waiting, not working. */
export const QUIET_AFTER = 30;

/** Seconds since the turn last produced anything, for "已 N 秒没有新输出" (never negative). */
export function quietSeconds(changedAt: number, now: number): number {
  return Math.max(0, Math.floor((now - changedAt) / 1000));
}

/** "45 秒没动静", "5 分钟没动静", "1 小时 5 分钟没动静" — how long a quiet turn has been quiet. */
export function quietLabel(seconds: number): string {
  const s = Math.max(0, Math.floor(seconds));
  if (s < 60) return `${s} 秒没动静`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m} 分钟没动静`;
  const hours = Math.floor(m / 60);
  const rest = m % 60;
  return `${hours} 小时${rest ? ` ${rest} 分钟` : ""}没动静`;
}

/**
 * A running turn in three facts, for the places that show it away from its conversation (a
 * sidebar row, the session header). `since` is when the turn started and `at` when this page
 * last saw it produce something; either may be unknown — then its line is left out rather than
 * guessed (a turn that began before the page loaded has no start time here).
 */
export function liveProgress(
  items: TranscriptItem[],
  { since, at, now }: { since?: number; at?: number; now: number },
): { elapsed?: string; activity: string; quiet: number; quietText?: string } {
  const quiet = at === undefined ? 0 : quietSeconds(at, now);
  const elapsed = since === undefined ? undefined : duration(now - since);
  return {
    ...(elapsed === undefined ? {} : { elapsed }),
    activity: liveActivity(items),
    quiet,
    ...(quiet >= QUIET_AFTER ? { quietText: quietLabel(quiet) } : {}),
  };
}

/** The size of one item's content: equal strings mean it produced nothing new. */
function produced(item: TranscriptItem): string {
  switch (item.type) {
    case "output":
      return `${item.stream}:${item.text.length}`;
    case "tool_call":
      return `${item.key ? toolKeyString(item.key) : "unknown"}:${toolPresentation(item).state}:${item.output?.length ?? 0}:${item.detail?.arguments?.length ?? 0}`;
    default:
      return item.type;
  }
}

/** A key that changes exactly when the turn produced something (a step, more output, more text). */
export function liveKey(items: TranscriptItem[]): string {
  return `${items.length}|${items.slice(-3).map(produced).join("|")}`;
}

type LiveNow = {
  /** The newest thing in one line: a step as `stepLine` writes it, or the last line of a stream. */
  title: string;
  /** A running command's newest output lines; `hidden` older ones were left out above them. */
  output?: { lines: string[]; hidden: number };
};

/**
 * What a running turn is producing right now: the last step's line and, while a command still
 * runs, the tail of its output (`maxLines`, as the step itself shows while running). A stream of
 * reasoning or text is its last line only: the whole thing is in the steps above.
 */
export function liveNow(items: TranscriptItem[], cwd?: string, maxLines = 3): LiveNow | undefined {
  const last = items[items.length - 1];
  if (!last) return undefined;
  if (last.type === "output") {
    const line = last.text
      .split("\n")
      .map((l) => l.trimEnd())
      .filter((l) => l.length > 0)
      .pop();
    return line === undefined ? undefined : { title: line };
  }
  if (last.type !== "tool_call") return undefined;
  const title = stepLine(last, cwd);
  const live = toolRunning(last);
  if (!live || !last.output) return { title };
  const tail = tailLines(last.output, maxLines);
  const lines = tail.text.split("\n").filter((l) => l.length > 0);
  return lines.length ? { title, output: { lines, hidden: tail.hidden } } : { title };
}

/** "42s", "3m 05s", "1h 02m". */
export function duration(ms: number): string {
  const secs = Math.max(0, Math.round(ms / 1000));
  if (secs < 60) return `${secs}s`;
  const m = Math.floor(secs / 60);
  if (m < 60) return `${m}m ${String(secs % 60).padStart(2, "0")}s`;
  return `${Math.floor(m / 60)}h ${String(m % 60).padStart(2, "0")}m`;
}
