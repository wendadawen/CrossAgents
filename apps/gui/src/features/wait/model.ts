/**
 * 「等你」的 view-model（docs/design/v5 README §2.5、§3.3、§6；ARCHITECTURE §2.1）。
 *
 * 把 question、permission、待批准的计划、待合并的轮汇成一组条目；列表顶部和对话输入框上方共用
 * 这一份输出。纯函数：不 import React 和数据层运行时，now 作参数。出错、通知不进「等你」
 * （失败只是列表行的红点）。逻辑读自旧的 lib/todos.ts 和待办页（已删）。
 */
import type { Agent } from "@bindings/Agent";
import type { HumanItem } from "@bindings/HumanItem";
import type { Run } from "@bindings/Run";
import type { Task } from "@bindings/Task";
import type { Work } from "@bindings/Work";
import { planWaitsForPerson } from "../../lib/policy.ts";
import { sessionOfOf, type AgentRelations } from "../../lib/relations.ts";
import { runState } from "../../lib/taskState.ts";

/** question 回答；confirm 允许 / 不允许等确认；plan 批准计划；merge 合并一轮。 */
export type WaitKind = "question" | "confirm" | "plan" | "merge";

/** 一条「等你」。文案已按 README §6 写好，展示组件直接画。 */
export type WaitItem = {
  /** 来源的稳定 id：HumanItem.id 或 RunId。 */
  id: string;
  kind: WaitKind;
  /** 一句话：「Theo 问：二维码多久过期？」「第 1 轮做完了，等你合并」。 */
  text: string;
  /** 所在的对话：标题，和去那里的路由（对话页，不含卡片锚点）。 */
  conversation: { title: string; route: string };
  /** 直接到那张卡片的路由（问题带 HumanItem id）。 */
  route: string;
  /** 是谁在问 / 在等。 */
  who: { id: string; name: string };
  /** 问题给的选项（question、confirm）；计划和合并没有。 */
  options: string[];
  /** 没人回答时的默认选项。 */
  defaultOption: string | null;
  /** 卡片能直接写回答（question 且无固定选项集合之外的限制）。 */
  canWrite: boolean;
  /** 比一句话更多的内容（提案的请求等）。 */
  detail: string | null;
  /** 开始等的时间（ISO）；无效时间排在最后。 */
  since: string;
  /** 处理后显示的结果词：已回答 / 已允许 / 已批准 / 已合并到 <分支>。 */
  doneWord: string;
  /** 问题到点按默认选项的时间；没有则 null。 */
  timeoutAt: string | null;
};

export type WaitRun = {
  run: Run & { pending_since?: string | null };
  tasks: readonly Task[];
};

export type WaitInput = {
  items: readonly HumanItem[];
  runs: readonly WaitRun[];
  /** 提问的人和对话标题要用到的 agent（含已归档的也无妨）。 */
  agents: readonly (Pick<Agent, "id" | "name" | "topic"> & Pick<AgentRelations, "session_of">)[];
  works: readonly Pick<Work, "id" | "title" | "lead">[];
  now: number;
};

const path = (...parts: string[]) => "#/" + parts.map(encodeURIComponent).join("/");

const agentName = (agent: { id: string; name: string } | undefined, id: string) => agent?.name || id;
const conversationTitle = (agent: Pick<Agent, "name" | "topic"> | undefined, fallback: string) => agent?.topic?.trim() || agent?.name || fallback;

/** 权限请求的正文是「{谁} 想要执行（{原因}）：\n{命令}」，取命令。 */
function commandOf(text: string): string | undefined {
  const at = text.lastIndexOf("：\n");
  const tail = (at >= 0 ? text.slice(at + 2) : "").trim();
  return tail || undefined;
}

/** 提问的一句话（README §6）。 */
function humanText(item: HumanItem, agentWho: string): { kind: WaitKind; text: string; doneWord: string; who: string } {
  // 权限请求的正文里 hub 已把克隆的执行会话换成队友名（「{who} 想要执行（…）」），用它。
  const named = item.action === "approval" ? /^(.+?) 想要执行/.exec(item.text)?.[1]?.trim() : undefined;
  const who = named || agentWho;
  if (item.action === "approval") {
    const command = commandOf(item.text);
    return { kind: "confirm", text: command ? `${who} 要运行 ${command}` : `${who} 要你确认：${item.text.trim()}`, doneWord: "已允许", who };
  }
  if (item.action === "work") return { kind: "confirm", text: `${who} 想开始：${item.text.trim()}`, doneWord: "已确认", who };
  if (item.action === "budget") return { kind: "confirm", text: `${who}：${item.text.trim()}`, doneWord: "已确认", who };
  return { kind: "question", text: `${who} 问：${item.text.trim()}`, doneWord: "已回答", who };
}

/** 同一个作品（work_id）的轮按创建时间排号，第一轮是 1；没有 work_id 的算第 1 轮。 */
export function roundNumber(run: Run, runs: readonly { run: Run }[]): number {
  if (!run.work_id) return 1;
  const own = Date.parse(run.created_at);
  const before = runs.filter(({ run: other }) => other.id !== run.id && other.work_id === run.work_id && Date.parse(other.created_at) < own).length;
  return before + 1;
}

/** 一轮做完了，还没合并：见 views/RunSide.tsx 的 awaitsLanding（在原目录里做的没有合并这回事）。 */
export function awaitsMerge(run: Run): boolean {
  return run.status === "completed" && !run.landed && !run.in_place && !run.nothing_to_land;
}

/**
 * 当下需要人处理的事：每条来源只出一次，最久的在前。无效时间用 now 兜底，
 * 不会因为时间坏了就把等着的事藏起来。
 */
export function toWaitItems({ items, runs, agents, works, now }: WaitInput): WaitItem[] {
  const out = new Map<string, WaitItem>();
  const byAgent = new Map(agents.map((a) => [a.id, a]));
  const workById = new Map(works.map((w) => [w.id, w]));
  const byRun = new Map(runs.map((r) => [r.run.id, r]));
  const add = (key: string, item: WaitItem) => {
    if (!out.has(key)) out.set(key, item);
  };

  /** 一轮所在的对话：团队对话（有 work）去工作组页（第 3 轮改），否则是 Leader 的对话。 */
  const runConversation = (run: Run) => {
    const work = run.work_id ? workById.get(run.work_id) : undefined;
    const lead = byAgent.get(run.planner);
    if (work) return { title: work.title.trim() || conversationTitle(lead, "对话"), route: path("work", work.id) };
    return { title: conversationTitle(lead, "对话"), route: run.planner ? path("s", run.planner) : path("runs", run.id) };
  };

  for (const item of items) {
    // 出错、通知不进「等你」；已处理的也不在。
    if (item.status !== "open" || item.kind === "notice") continue;
    const agent = byAgent.get(item.from);
    // 执行者是队友的克隆会话：问题里的「X 问」写队友名，不写克隆会话名（和权限请求一样）。
    const who = sessionOfOf(agent)?.name || agentName(agent, item.from);
    const { kind, text, doneWord, who: shownWho } = humanText(item, who);
    const detail = item.run_id ? byRun.get(item.run_id) : undefined;
    // 带 run_id 的（执行者的问题和权限请求也是）属于那一轮所在的对话：团队对话或 Leader 的对话；
    // 执行者自己的对话不在列表里。
    const conversation = detail ? runConversation(detail.run) : { title: conversationTitle(agent, item.from), route: path("s", item.from) };
    add(`human:${item.id}`, {
      id: item.id,
      kind,
      text,
      conversation,
      route: path("s", item.from, "questions", item.id),
      who: { id: item.from, name: shownWho },
      options: [...item.options],
      defaultOption: item.default,
      canWrite: kind === "question",
      detail: item.detail,
      since: item.created_at,
      doneWord,
      timeoutAt: item.timeout_at,
    });
  }

  /** 「看看」去的地方：团队对话里带上轮的 id，已在该工作组页时也真的切到那一轮，而不是地址没变、停在最新一轮。 */
  const roundRoute = (run: Run, conversation: { route: string }) => (run.work_id && workById.has(run.work_id) ? `${conversation.route}/${encodeURIComponent(run.id)}` : conversation.route);

  for (const { run } of runs) {
    const round = roundNumber(run, runs);
    // 真有一个待处理的 approval 条目时，计划卡不再重复（和旧待办页一致）。
    const hasApproval = items.some((i) => i.status === "open" && i.action === "approval" && i.run_id === run.id && !i.task_id);
    const planner = byAgent.get(run.planner);
    const who = { id: run.planner, name: agentName(planner, run.planner) };
    const conversation = runConversation(run);
    if (run.status === "awaiting_approval" && runState(run.status).bucket === "needs_you" && planWaitsForPerson(run) && !hasApproval) {
      add(`run:${run.id}`, {
        id: run.id,
        kind: "plan",
        text: `第 ${round} 轮的计划，等你批准`,
        conversation,
        route: roundRoute(run, conversation),
        who,
        options: [],
        defaultOption: null,
        canWrite: false,
        detail: run.title || null,
        since: run.pending_since ?? run.created_at,
        doneWord: "已批准",
        timeoutAt: null,
      });
    } else if (awaitsMerge(run)) {
      const base = run.base_branch || "main";
      add(`run:${run.id}`, {
        id: run.id,
        kind: "merge",
        text: `第 ${round} 轮做完了，等你合并`,
        conversation,
        route: roundRoute(run, conversation),
        who,
        options: [],
        defaultOption: null,
        canWrite: false,
        detail: run.summary,
        since: run.pending_since ?? run.updated_at ?? run.created_at,
        doneWord: `已合并到 ${base}`,
        timeoutAt: null,
      });
    }
  }

  const time = (item: WaitItem) => (Number.isFinite(Date.parse(item.since)) ? Date.parse(item.since) : now);
  return [...out.values()].sort((a, b) => time(a) - time(b));
}

/** 「等你 3」里的 3。 */
export function waitCount(items: readonly WaitItem[]): number {
  return items.length;
}

/** 列表顶部最多先显示 cap 条，余下的用「还有 N 项」展开。 */
export function visibleWaits<T>(items: readonly T[], { cap = 3, expanded = false }: { cap?: number; expanded?: boolean } = {}): { items: T[]; remaining: number } {
  const limit = Number.isFinite(cap) ? Math.max(0, Math.floor(cap)) : 3;
  const shown = expanded ? [...items] : items.slice(0, limit);
  return { items: shown, remaining: items.length - shown.length };
}

/** 一条处理完了的结果：「已回答：5 分钟」——结果词加上等了多久；等了不到一分钟只写结果词。 */
export function waitResult(item: Pick<WaitItem, "doneWord" | "since">, now: number): string {
  const since = Date.parse(item.since);
  const word = item.doneWord;
  if (!Number.isFinite(since) || now - since < 60_000) return word;
  const minutes = Math.floor((now - since) / 60_000);
  const span = minutes < 60 ? `${minutes} 分钟` : minutes < 1440 ? `${Math.floor(minutes / 60)} 小时` : `${Math.floor(minutes / 1440)} 天`;
  return `${word}：${span}`;
}

/**
 * 按选项回答后的结果词：问题答「不允许」「拒绝」一类的是「已拒绝」，其余按种类。
 * 权限请求的拒绝选项是「拒绝」，允许选项是「允许」（crates/orchestrator approval.rs）。
 */
export function doneWordFor(item: Pick<WaitItem, "kind" | "doneWord">, answer?: string): string {
  if (item.kind === "confirm" && answer && /^(拒绝|不允许)$/.test(answer.trim())) return "已拒绝";
  return item.doneWord;
}
