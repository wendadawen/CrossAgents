import type { RosterEntry } from "@bindings/RosterEntry";
import type { StopReason } from "@bindings/StopReason";
import type { Work } from "@bindings/Work";
import { chatTitleOf } from "./workGroup.ts";

export type NoticeAgent = Pick<RosterEntry, "id" | "name" | "topic" | "session_domain" | "team_work_id" | "now">;
export type NoticeWork = Pick<Work, "id" | "title">;
type Notice = { title: string; body: string; agentId: string };
type NoticeLookup = {
  agent: (id: string) => Promise<NoticeAgent | undefined>;
  work: (id: string) => Promise<NoticeWork | undefined>;
};

// Bound the identity lookup as a whole. A slow or unavailable Hub can still produce an accurate
// neutral notice. Late responses are never used to issue another notification for this turn.
const IDENTITY_WAIT_MS = 5_000;

async function readIdentity<T>(read: () => Promise<T | undefined>, deadline: number): Promise<T | undefined> {
  const remaining = deadline - Date.now();
  if (remaining <= 0) return undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    return await Promise.race([
      read(),
      new Promise<undefined>(resolve => { timer = setTimeout(resolve, remaining); }),
    ]);
  } catch {
    return undefined;
  } finally {
    clearTimeout(timer);
  }
}

const CLAIM_ROLE: Record<NonNullable<NoticeAgent["now"]>["kind"], string> = {
  lead: "Leader",
  working: "执行",
  reviewing: "审核",
};

const END_BODY: Record<Exclude<StopReason, "cancelled">, string> = {
  end_turn: "回复完了",
  error: "出错了，需要你看一下",
  interrupted: "回复已中断",
  refusal: "回复被拒绝",
  max_tokens: "已达到回复长度上限",
  max_turn_requests: "已达到本轮请求上限",
};

/** Resolve a turn from the persisted roster identity and its owning Work. An active claim can
 * describe the agent's role, but the turn event has no task or round completion information.
 * Keep task keys, run titles and message content out of system notices. */
export async function resolveTurnNotice(id: string, stopReason: StopReason, lookup: NoticeLookup): Promise<Notice | undefined> {
  // The person already knows about a turn they cancelled.
  if (stopReason === "cancelled") return undefined;
  const deadline = Date.now() + IDENTITY_WAIT_MS;
  const agent = await readIdentity(() => lookup.agent(id), deadline);
  const body = END_BODY[stopReason];
  if (!agent || agent.id !== id) return { title: "CrossAgents", body, agentId: id };
  if (agent.session_domain === "solo") return { title: chatTitleOf(agent), body, agentId: id };
  if (agent.session_domain !== "team") return { title: "CrossAgents", body, agentId: id };
  const owner = agent.team_work_id;
  const work = owner ? await readIdentity(() => lookup.work(owner), deadline) : undefined;
  const team = work && work.id === owner ? work.title.trim() || "团队" : "团队";
  const role = agent.now ? CLAIM_ROLE[agent.now.kind] : undefined;
  return {
    title: `${team} · ${agent.name}`,
    body: role && stopReason === "end_turn" ? `${role} · ${body}` : body,
    agentId: id,
  };
}
