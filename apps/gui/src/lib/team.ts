// The team of a new or running work group, as people edit it: a row per teammate (vendor and
// model, reasoning effort). Pure, so the defaults and what is read back are tested
// (team.test.ts); the rows themselves are in team.tsx.

import type { RunPolicy } from "@bindings/RunPolicy";
import { workerModelFor } from "./models.ts";

/** A model to run on, and which login of its vendor pays for it (absent: the default one). */
export type Choice = { plugin: string; model: string; account?: string };

/** A teammate to be made: a model and login, the reasoning effort ("" is the default) and the
 *  speed tier ("" or absent is Standard). */
export type Member = Choice & { effort: string; speed?: string };

export const DEFAULT_TEAM_SIZE = 2;

/** `n` teammates on the Leader's login, each on its vendor's Sonnet (else the Leader's model). */
export function defaultTeam(leader: Choice, models: string[], n = DEFAULT_TEAM_SIZE): Member[] {
  const model = workerModelFor(models, leader.model);
  return Array.from({ length: n }, () => ({ plugin: leader.plugin, model, ...(leader.account ? { account: leader.account } : {}), effort: "" }));
}

/** A teammate added to a team: the last one's setting, else the default. */
export function nextMember(team: Member[], fallback: Member): Member {
  return { ...(team[team.length - 1] ?? fallback) };
}

/** What was remembered on this device: a list of at least one member, else nothing. */
export function parseTeam(value: unknown): Member[] | undefined {
  if (!Array.isArray(value) || value.length === 0) return undefined;
  const team: Member[] = [];
  for (const m of value) {
    if (!m || typeof m !== "object") return undefined;
    const { plugin, model, account, effort, speed } = m as Record<string, unknown>;
    if (typeof plugin !== "string" || typeof model !== "string" || !plugin || !model) return undefined;
    team.push({ plugin, model, ...(typeof account === "string" && account ? { account } : {}), effort: typeof effort === "string" ? effort : "", ...(typeof speed === "string" && speed ? { speed } : {}) });
  }
  return team;
}

/** Whether every member is a model the hub offers now. */
export function teamOffered(team: Member[], offered: { name: string; models: string[] }[]): boolean {
  return team.every((m) => offered.some((p) => p.name === m.plugin && p.models.includes(m.model)));
}

/** "2 人 · 最多同时做 2 个任务": each teammate does one task at a time, so the team is the limit. */
export function teamLine(members: number): string {
  if (members === 0) return "还没有队员 · 任务由 Leader 的副本一个一个做";
  return `${members} 人 · 最多同时做 ${members} 个任务`;
}

/** The caps typed on the form ($, minutes, thousands of tokens), blank for none. */
export function budgetOf(usd: string, minutes: string, kTokens: string): RunPolicy["budget"] {
  const num = (s: string) => (s.trim() && Number(s) > 0 ? Number(s) : null);
  const k = num(kTokens);
  return { max_usd: num(usd), max_minutes: num(minutes), max_tokens: k === null ? null : Math.round(k * 1000) };
}
