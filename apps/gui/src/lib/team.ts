// The team of a new or running work group, as people edit it: a row per teammate (vendor and
// model, reasoning effort). Pure, so the defaults and what is read back are tested
// (team.test.ts); the rows themselves are in team.tsx.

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

/** Whether every member is a valid, usable model/account choice offered now. */
export function teamOffered(
  team: Member[],
  offered: { name: string; models: string[] }[],
  isValidChoice?: (choice: Choice) => boolean,
): boolean {
  if (isValidChoice) {
    return team.every((m) => isValidChoice(m));
  }
  return team.every((m) => offered.some((p) => p.name === m.plugin && p.models.includes(m.model)));
}

/** Concise member count; concurrency detail belongs in a hover tooltip (`teamConcurrencyTip`). */
export function teamLine(members: number): string {
  if (members === 0) return "未添加成员";
  return `${members} 人`;
}

/** Hover tooltip explaining team concurrency. */
export function teamConcurrencyTip(members: number): string {
  if (members === 0) return "未添加成员时，任务由 Leader 副本依次执行";
  return "每位成员同时执行 1 个任务";
}
