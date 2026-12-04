import type { AccountQuota } from "@bindings/AccountQuota";
import type { AttachmentUpload } from "@bindings/AttachmentUpload";
import type { CreateAgentRequest } from "@bindings/CreateAgentRequest";
import type { CreateRunRequest } from "@bindings/CreateRunRequest";
import type { PluginInfo } from "@bindings/PluginInfo";
import { preferredAccount } from "../../lib/accounts.ts";
import { DEFAULT_INTERVAL_SECONDS, DEFAULT_MAX_ATTEMPTS } from "../../lib/continuation.ts";
import { effortLevels, speedKept, speedsOf } from "../../lib/modelSelection.ts";
import { configWithPermission, teamPermissionValue, type PermissionChoice } from "../../lib/permission.ts";
import { presetPolicy, type Preset } from "../../lib/policy.ts";
import { cursorMode, usesVariantReasoning } from "../../lib/reasoning.ts";
import { newChatRequest } from "../../lib/sessionChoice.ts";
import { defaultTeam, teamOffered, type Choice, type Member } from "../../lib/team.ts";
import type { Lead, Mode, OfferedPlugin } from "./model.ts";

function isUsableAccount(a: AccountQuota): boolean {
  return a.status.logged_in && !a.at_risk && !a.egress_block;
}

export function isUsableChoice(
  c: Choice,
  offered: readonly OfferedPlugin[],
  quotaAccounts?: readonly AccountQuota[],
): boolean {
  const plugin = offered.find((p) => p.name === c.plugin && p.models.includes(c.model));
  if (!plugin) return false;
  if (!quotaAccounts) return true;
  const logins = quotaAccounts.filter((a) => a.account.provider === c.plugin);
  if (logins.length === 0) return true;
  if (c.account) {
    const match = logins.find((a) => a.account.id === c.account);
    return !!match && isUsableAccount(match);
  }
  return logins.some(isUsableAccount);
}

export function firstUsableChoice(
  offered: readonly OfferedPlugin[],
  quotaAccounts?: readonly AccountQuota[],
): Choice | undefined {
  for (const p of offered) {
    if (!p.models.length) continue;
    if (!quotaAccounts) return { plugin: p.name, model: p.models[0] };
    const logins = quotaAccounts.filter((a) => a.account.provider === p.name);
    if (logins.length === 0) return { plugin: p.name, model: p.models[0] };
    const usable = logins.filter(isUsableAccount);
    if (usable.length === 0) continue;
    const chosen = logins.length > 1 ? preferredAccount(usable) : undefined;
    const model =
      chosen && !p.models_pinned && chosen.models.length > 0
        ? (p.models.find((m) => chosen.models.some((cm) => cm.id === m)) ?? p.models[0])
        : p.models[0];
    return { plugin: p.name, model, ...(chosen ? { account: chosen.account.id } : {}) };
  }
  return offered[0] && offered[0].models.length ? { plugin: offered[0].name, model: offered[0].models[0] } : undefined;
}

export function leadingModel(
  text: string,
  offered: readonly OfferedPlugin[],
  chatModel?: Choice,
): { choice: Choice; rest: string } | undefined {
  const m = /^@(\S+)\s*/.exec(text);
  if (!m) return undefined;
  const wanted = m[1].toLowerCase();
  const pick = (plugin: string, model: string) => {
    const account = chatModel?.plugin === plugin ? chatModel.account : undefined;
    return { choice: { plugin, model, ...(account ? { account } : {}) }, rest: text.slice(m[0].length).trim() };
  };
  for (const p of offered) {
    const model = p.models.find((x) => x.toLowerCase() === wanted);
    if (model) return pick(p.name, model);
  }
  for (const p of offered) {
    if (!usesVariantReasoning(p.name)) continue;
    const model = p.models.find((x) => cursorMode(x).base.toLowerCase() === wanted);
    if (model) return pick(p.name, model);
  }
  return undefined;
}

type SlashModelMatch =
  | { kind: "open" }
  | { kind: "pick"; choice: Choice }
  | { kind: "not_found"; query: string };

/** `/model` opens the picker; `/model <query>` selects the first matching offered model. */
export function matchSlashModel(
  typed: string,
  offered: readonly OfferedPlugin[],
  chatModel?: Choice,
): SlashModelMatch | undefined {
  const m = /^\/model(?:\s+(.*))?$/i.exec(typed);
  if (!m) return undefined;
  const q = (m[1] ?? "").trim().toLowerCase();
  if (!q) return { kind: "open" };
  const hit = offered
    .flatMap((p) => p.models.map((model) => ({ plugin: p.name, model })))
    .find((x) => `${x.plugin} ${x.model}`.toLowerCase().includes(q));
  if (!hit) return { kind: "not_found", query: q };
  const account = chatModel?.plugin === hit.plugin ? chatModel.account : undefined;
  return { kind: "pick", choice: { ...hit, ...(account ? { account } : {}) } };
}

export function resolveReasoning(input: {
  plugins?: readonly PluginInfo[];
  mode: Mode;
  chatModel?: Choice;
  lead?: Lead;
  effortPick: string;
  speedPick: string;
}) {
  const { plugins, mode, chatModel, lead, effortPick, speedPick } = input;
  const effortPlugin = plugins?.find((p) => p.name === (mode === "chat" ? chatModel?.plugin : lead?.plugin));
  const effortModel = mode === "chat" ? chatModel?.model : lead?.model;
  const levels = effortLevels(effortPlugin?.efforts_by_model?.[effortModel ?? ""] ?? effortPlugin?.efforts);
  const effortOn = levels.some((l) => l.value === effortPick) ? effortPick : "";
  const effort = effortOn || undefined;
  const speedOn = speedKept(speedsOf(effortPlugin, effortModel), speedPick);
  const speed = speedOn || undefined;
  const activeChoice: Choice | undefined = mode === "chat" ? chatModel : lead;
  const activePlugin = plugins?.find((p) => p.name === activeChoice?.plugin);
  return { effortPlugin, effortModel, levels, effortOn, effort, speedOn, speed, activeChoice, activePlugin };
}

export function resolveTeamSelection(input: {
  teamPick?: Member[];
  activeChoice?: Choice;
  plugins?: readonly PluginInfo[];
  offered: readonly OfferedPlugin[];
  quotaAccounts?: readonly AccountQuota[];
}): { defaults: Member[]; team: Member[] } {
  const { teamPick, activeChoice, plugins, offered, quotaAccounts } = input;
  const pluginModels = activeChoice ? plugins?.find((p) => p.name === activeChoice.plugin)?.models ?? [] : [];
  const defaults = activeChoice ? defaultTeam(activeChoice, pluginModels) : [];
  const valid =
    teamPick &&
    teamOffered(teamPick, [...offered]) &&
    teamPick.every((m) => isUsableChoice(m, offered, quotaAccounts));
  return { defaults, team: valid ? teamPick : defaults };
}

export function resolveManualPathLabels(hubLabel: string): { placeholder: string; ariaLabel: string } {
  return {
    placeholder: `${hubLabel}上的路径，例如 /home/me/project 或 C:\\work\\project`,
    ariaLabel: `${hubLabel}上的路径`,
  };
}

export function resolveHomeReady(input: {
  busy: boolean;
  request: string;
  mode: Mode;
  chatModel?: Choice;
  lead?: Lead;
  where?: string;
}): boolean {
  if (input.busy || !input.request.trim()) return false;
  return input.mode === "chat" ? !!input.chatModel : !!input.lead && !!input.where;
}

export function homeMissingNote(input: {
  agentsLoaded: boolean;
  pluginsLoaded: boolean;
  offeredLength: number;
  noModelsText: string;
}): string | undefined {
  if (!input.agentsLoaded || !input.pluginsLoaded) return undefined;
  if (!input.offeredLength) return input.noModelsText;
  return undefined;
}

export function buildStartChatPayload(input: {
  choice: Choice;
  text: string;
  cwd?: string;
  effort?: string;
  speed?: string;
  chatPermission: PermissionChoice;
  chatWorktree: boolean;
}): CreateAgentRequest {
  const body = newChatRequest(input.choice, input.text, input.cwd ?? "", input.effort, input.speed);
  return {
    ...body,
    config: configWithPermission(body.config, input.chatPermission),
    ...(input.chatWorktree && input.cwd ? { worktree: true } : {}),
  };
}

export function buildCreateRunPayload(input: {
  request: string;
  plannerId: string;
  teamIds: string[];
  attachments: AttachmentUpload[];
  workPermission: PermissionChoice;
  preset: Preset;
}): CreateRunRequest {
  return {
    request: input.request.trim(),
    title: null,
    planner: input.plannerId,
    worker: input.teamIds[0],
    reviewer: null,
    auto_approve: false,
    max_attempts: null,
    team: input.teamIds,
    team_permission: teamPermissionValue(input.workPermission),
    attachments: input.attachments,
    policy: {
      ...presetPolicy(input.preset),
      continuation: { max_attempts: DEFAULT_MAX_ATTEMPTS, interval_seconds: DEFAULT_INTERVAL_SECONDS },
    },
  };
}
