// Folding a turn's steps. Pure, tested in workGroups.test.ts.
import type { TranscriptItem } from "@bindings/TranscriptItem";
import { toolPresentation } from "./toolcall.ts";

export type Step =
  | Extract<TranscriptItem, { type: "tool_call" }>
  | Extract<TranscriptItem, { type: "output" }>
  | Extract<TranscriptItem, { type: "permission" }>;

export type Block =
  | { kind: "item"; item: TranscriptItem }
  /** `closed`: something that does not fold came after, so the run folds to its summary. */
  | { kind: "steps"; steps: Step[]; closed: boolean };

/** The CrossAgents tools whose calls change something: shown as cards, never folded. */
const ACTION_TOOLS = ["agent_spawn", "agent_retire", "agent_set_model", "task_accept", "task_drop", "run_land", "run_finish", "plan_submit"] as const;
export type ActionTool = (typeof ACTION_TOOLS)[number];

const MCP_PREFIX = "mcp__crossagents__";
const DOT_PREFIX = "crossagents.";

/** "crossagents.agent_spawn" or "mcp__crossagents__agent_spawn" → "agent_spawn"; other tools → undefined. */
export function actionOf(item: TranscriptItem): ActionTool | undefined {
  if (item.type !== "tool_call") return undefined;
  const name = builtinToolName(item.title);
  return name && (ACTION_TOOLS as readonly string[]).includes(name) ? (name as ActionTool) : undefined;
}

function builtinToolName(title: string): string | undefined {
  const name = title.startsWith(MCP_PREFIX)
    ? title.slice(MCP_PREFIX.length)
    : title.startsWith(DOT_PREFIX)
      ? title.slice(DOT_PREFIX.length)
      : undefined;
  if (!name || name.includes("__")) return undefined;
  return name;
}

const isStep = (item: TranscriptItem): item is Step =>
  (item.type === "tool_call" && !actionOf(item)) || item.type === "permission" || (item.type === "output" && item.stream === "thought");

/**
 * Groups a turn's items into folded step runs and standalone blocks.
 */
export function workGroups(items: TranscriptItem[]): Block[] {
  const blocks: Block[] = [];
  let run: Step[] = [];
  const flush = (closed: boolean) => {
    if (run.length) blocks.push({ kind: "steps", steps: run, closed: closed && run.length > 1 });
    run = [];
  };
  for (const item of items) {
    if (isStep(item)) {
      run.push(item);
    } else {
      flush(true);
      blocks.push({ kind: "item", item });
    }
  }
  flush(false);
  return blocks;
}

type Category = "command" | "edit" | "read" | "search" | "thought" | "tool" | "permission";

export function stepCategory(step: Step): Category {
  if (step.type === "output") return "thought";
  if (step.type === "permission") return "permission";
  switch (step.kind) {
    case "execute":
      return "command";
    case "edit":
    case "delete":
    case "move":
      return "edit";
    case "read":
      return "read";
    case "search":
    case "fetch":
      return "search";
    case "think":
      return "thought";
    default:
      return "tool";
  }
}

const PHRASE: Record<Category, (n: number) => string> = {
  command: (n) => `${n} 个命令`,
  edit: (n) => `${n} 次编辑`,
  read: (n) => `读了 ${n} 个文件`,
  search: (n) => `${n} 次搜索`,
  tool: (n) => `${n} 次工具调用`,
  thought: (n) => `推理 ${n} 段`,
  permission: (n) => `${n} 条历史审批（结果未知）`,
};
const ORDER: Category[] = ["command", "edit", "read", "search", "tool"];

export const failed = (step: Step) => step.type === "tool_call" && toolPresentation(step).tone === "danger";

/** One line for a folded run: what it did, by kind; reasoning is named only when alone. */
export function summarize(steps: Step[]): string {
  const counts = new Map<Category, number>();
  for (const step of steps) counts.set(stepCategory(step), (counts.get(stepCategory(step)) ?? 0) + 1);
  const parts = ORDER.filter((c) => counts.has(c)).map((c) => PHRASE[c](counts.get(c)!));
  if (!parts.length && counts.has("thought")) parts.push(PHRASE.thought(counts.get("thought")!));
  if (counts.has("permission")) parts.push(PHRASE.permission(counts.get("permission")!));
  const outcomes = new Map<string, number>();
  for (const step of steps) {
    if (step.type !== "tool_call") continue;
    const { state, label, tone } = toolPresentation(step);
    if (state !== "succeeded" && tone !== "running") outcomes.set(label, (outcomes.get(label) ?? 0) + 1);
  }
  for (const [label, count] of outcomes) parts.push(`${count} 个${label}`);
  return parts.join(" · ");
}

/** `text` with the working directory left out of the paths in it. */
export function relativeTo(text: string, cwd?: string): string {
  const dir = cwd?.replace(/[\\/]+$/, "");
  if (!dir) return text;
  const pattern = dir
    .split(/[\\/]/)
    .map((part) => part.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"))
    .join("[\\\\/]");
  const flags = /^[a-z]:/i.test(dir) ? "gi" : "g";
  const path = "(?:[\\\\/]([^\\s\"',;|&<>]*)|(?=[\"',;|&<>\\s]|$))";
  return text.replace(new RegExp(`${pattern}${path}`, flags), (_m, rest?: string) => {
    const tail = (rest ?? "").replace(/[\\/]+$/, "");
    return tail ? tail.replace(/\\/g, "/") : ".";
  });
}

/** A tool step as one short line: `$ cmd`, `✎ file`, else its title; paths inside `cwd` are shortened. */
export function stepLine(step: Extract<TranscriptItem, { type: "tool_call" }>, cwd?: string): string {
  const title = relativeTo(step.title, cwd);
  switch (stepCategory(step)) {
    case "command":
      return `$ ${title}`;
    case "edit":
      return `✎ ${title.replace(/^(Edit|Write) /, "")}`;
    default:
      return title;
  }
}
