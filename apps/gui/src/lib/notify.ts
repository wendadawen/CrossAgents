import type { RosterEntry } from "@bindings/RosterEntry";
import type { StopReason } from "@bindings/StopReason";
import type { Work } from "@bindings/Work";

export type NoticeAgent = Pick<RosterEntry, "id" | "name" | "session_domain" | "team_work_id">;
export type NoticeWork = Pick<Work, "id" | "title" | "lead">;
type Notice = { title: string; body: string; agentId: string; workId: string };
type NoticeLookup = {
  agent: (id: string) => Promise<NoticeAgent | undefined>;
  work: (id: string) => Promise<NoticeWork | undefined>;
};

/** Share only the fresh persisted reads for one dispatch burst, scoped to its host and epoch. */
export function createNoticeLookup(
  readAgents: () => Promise<readonly NoticeAgent[]>,
  readWorks: () => Promise<readonly NoticeWork[]>,
  isCurrent: () => boolean,
): NoticeLookup {
  let agents: Promise<readonly NoticeAgent[]> | undefined;
  let works: Promise<readonly NoticeWork[]> | undefined;
  return {
    agent: async id => {
      if (!isCurrent()) return undefined;
      const roster = await (agents ??= readAgents());
      return isCurrent() ? roster.find(agent => agent.id === id) : undefined;
    },
    work: async id => {
      if (!isCurrent()) return undefined;
      const owned = await (works ??= readWorks());
      return isCurrent() ? owned.find(work => work.id === id) : undefined;
    },
  };
}

// Bound the identity lookup as a whole. An unavailable identity cannot authorize a notice,
// and late responses cannot issue another notification for this turn.
const IDENTITY_WAIT_MS = 5_000;

async function readIdentity<T>(read: () => Promise<T | undefined>, deadline: number): Promise<T | undefined> {
  const remaining = deadline - Date.now();
  if (remaining <= 0) return undefined;
  let timer: ReturnType<typeof globalThis.setTimeout> | undefined;
  try {
    return await Promise.race([
      read(),
      new Promise<undefined>(resolve => { timer = globalThis.setTimeout(() => resolve(undefined), remaining); }),
    ]);
  } catch {
    return undefined;
  } finally {
    globalThis.clearTimeout(timer);
  }
}

const END_BODY: Record<Exclude<StopReason, "cancelled">, string> = {
  end_turn: "回复完了",
  error: "出错了，需要你看一下",
  interrupted: "回复已中断",
  refusal: "回复被拒绝",
  max_tokens: "已达到回复长度上限",
  max_turn_requests: "已达到本轮请求上限",
};

/** A turn notice requires the persisted team identity and the owning Work's actual Leader.
 * The turn event only supplies the reply outcome; task/round lifecycle and human requests
 * have their own authoritative events. */
export async function resolveTurnNotice(id: string, stopReason: StopReason, lookup: NoticeLookup): Promise<Notice | undefined> {
  // The person already knows about a turn they cancelled.
  if (stopReason === "cancelled") return undefined;
  const deadline = Date.now() + IDENTITY_WAIT_MS;
  const agent = await readIdentity(() => lookup.agent(id), deadline);
  if (!agent || agent.id !== id || agent.session_domain !== "team" || !agent.team_work_id) return undefined;
  const owner = agent.team_work_id;
  const work = await readIdentity(() => lookup.work(owner), deadline);
  if (!work || work.id !== owner || work.lead !== id) return undefined;
  return {
    title: `${work.title.trim() || "团队"} · ${agent.name}`,
    body: END_BODY[stopReason],
    agentId: id,
    workId: work.id,
  };
}
