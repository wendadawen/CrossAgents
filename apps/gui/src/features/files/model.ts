import type { FileContentResponse } from "@bindings/FileContentResponse";
import type { FileEntry } from "@bindings/FileEntry";
import type { Agent } from "@bindings/Agent";
import type { Run } from "@bindings/Run";
import { projectPathOf } from "../../lib/projectView.ts";

/** Structural mirror of the hub's file scope, keeping pure model helpers decoupled from api.ts. */
export type FileScope =
  | { kind: "agent"; agent: string }
  | { kind: "run"; run: string }
  | { kind: "task"; run: string; task: string };

export type OpenFile = { scope: FileScope; path: string; line?: number };
export type DirState = FileEntry[] | "loading" | { error: string };
export type FileState = FileContentResponse | "loading" | { error: string } | null;

export function scopeKey(scope: FileScope): string {
  return scope.kind === "agent" ? `agent:${scope.agent}` : scope.kind === "run" ? `run:${scope.run}` : `task:${scope.run}:${scope.task}`;
}

export function scopeLabel(scope: FileScope): string {
  switch (scope.kind) {
    case "agent":
      return "会话工作目录";
    case "run":
      return "当前集成分支";
    case "task":
      return "任务工作树";
  }
}

export function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  return `${(n / 1024 / 1024).toFixed(1)} MB`;
}

export function parentDirs(path: string): string[] {
  const parts = path.split(/[\\/]/).filter(Boolean);
  return parts.slice(0, -1).map((_, i) => parts.slice(0, i + 1).join("/"));
}

export function loadedOf(file: FileState): FileContentResponse | null {
  return file && file !== "loading" && !("error" in file) ? file : null;
}

/** Resolve the product workspace for this scope, including historical rounds and task worktrees. */
export function scopeWorkspacePath(
  scope: FileScope,
  agent: Pick<Agent, "id" | "name" | "home"> | undefined,
  run: Pick<Run, "id" | "repo"> | undefined,
): string | undefined {
  if (scope.kind === "agent") return agent?.id === scope.agent ? projectPathOf(agent) : undefined;
  return run?.id === scope.run ? run.repo || undefined : undefined;
}

export function addTab(tabs: string[], path: string): string[] {
  return tabs.includes(path) ? tabs : [...tabs, path];
}

export function closeTabState(
  tabs: string[],
  active: string | null,
  closing: string,
): { tabs: string[]; active: string | null } {
  const at = tabs.indexOf(closing);
  const nextTabs = tabs.filter((tab) => tab !== closing);
  if (active !== closing) return { tabs: nextTabs, active };
  return {
    tabs: nextTabs,
    active: nextTabs[Math.min(at, nextTabs.length - 1)] ?? null,
  };
}
