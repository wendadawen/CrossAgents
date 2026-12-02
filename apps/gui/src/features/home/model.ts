// Pure workspace/storage/preset helpers for the Home start page.

import type { Agent } from "@bindings/Agent";
import type { Preset } from "../../lib/policy.ts";
import { homeOf, isChat, wsKey, wsName } from "../../lib/projectView.ts";
import type { Choice } from "../../lib/team.ts";

export const HOME_STORAGE_KEYS = {
  lead: "crossagents.lead",
  mode: "crossagents.mode",
  chatModel: "crossagents.chatModel",
  effort: "crossagents.chatEffort",
  speed: "crossagents.chatSpeed",
  preset: "crossagents.preset",
  team: "crossagents.team",
} as const;

export const CHATS_SCOPE = "__chats__";

/** Who leads a new run: always a new agent on this model, in the workspace picked. */
export type Lead = Choice;

/** A chat with one agent, or a run a lead plans and a team carries out. */
export type Mode = "chat" | "run";

export type WorkspaceOption = { key: string; path: string; name: string };

export type WorkspaceSummary = {
  key: string;
  path: string;
  name: string;
  runs: readonly unknown[];
  agents: readonly unknown[];
};

export type OfferedPlugin = {
  name: string;
  models: string[];
  models_pinned?: boolean;
};

export function isMode(v: unknown): v is Mode {
  return v === "chat" || v === "run";
}

export function isPreset(v: unknown): v is Preset {
  return v === "manual" || v === "semi" || v === "full";
}

/** The remembered lead, when it is a model; an older pick of an existing agent counts as none. */
export function asLead(v: unknown): Lead | undefined {
  if (!v || typeof v !== "object") return undefined;
  const { plugin, model, account } = v as Record<string, unknown>;
  if (typeof plugin !== "string" || typeof model !== "string") return undefined;
  return { plugin, model, ...(typeof account === "string" ? { account } : {}) };
}

/** Projects on the active host, excluding standalone chats. */
export function buildWorkspaceList(input: {
  all: readonly WorkspaceSummary[];
  agents: readonly Agent[];
}): WorkspaceOption[] {
  const map = new Map<string, WorkspaceOption>();
  for (const w of input.all) {
    if (w.key === CHATS_SCOPE) continue;
    if (w.runs.length > 0 || w.agents.length > 0) {
      map.set(w.key, { key: w.key, path: w.path, name: w.name });
    }
  }
  for (const a of input.agents) {
    if (isChat(a)) continue;
    const h = homeOf(a);
    if (!h) continue;
    const k = wsKey(h);
    if (!map.has(k)) map.set(k, { key: k, path: h, name: wsName(h) });
  }
  return [...map.values()].sort((a, b) => a.key.localeCompare(b.key));
}

export function resolveWorkspaceContext(input: {
  list: readonly WorkspaceOption[];
  scope: string;
  folder?: string;
}): {
  current?: WorkspaceOption;
  fallbackScopePath?: string;
  cwd?: string;
  wsLabel?: string;
} {
  const { list, scope, folder } = input;
  const current = scope ? list.find((w) => w.key === scope || w.key === wsKey(scope)) : undefined;
  const fallbackScopePath = scope && scope !== CHATS_SCOPE && /[\\/]/.test(scope) ? scope : undefined;
  const cwd = folder ?? current?.path ?? fallbackScopePath;
  const wsLabel = folder ? wsName(folder) : current?.name ?? (fallbackScopePath ? wsName(fallbackScopePath) : undefined);
  return { current, fallbackScopePath, cwd, wsLabel };
}
