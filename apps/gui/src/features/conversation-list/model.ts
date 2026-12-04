/**
 * 对话列表的 view-model。
 *
 * 输入是当前 Hub 的会话数据，输出是分组和行：置顶、各项目、
 * 不在项目里、已归档（最底下，默认收起）。一行最多一个点：等你 / 失败 / 在做，空闲没有点。
 * 团队对话就是一行普通对话（路由暂时仍指向工作组页）；执行者的对话不出现。
 * 纯函数：不 import React 和数据层运行时，now 作参数。
 */
import type { ExecutionActivity } from "@bindings/ExecutionActivity";
import { activityWord } from "../../lib/taskWord.ts";
import type { Agent } from "@bindings/Agent";
import type { ListAgentsResponse } from "@bindings/ListAgentsResponse";
import type { Run } from "@bindings/Run";
import type { SessionSearchHit } from "@bindings/SessionSearchHit";
import type { Task } from "@bindings/Task";
import type { Work } from "@bindings/Work";
import { compareInstants, listTime } from "../../lib/listTime.ts";
import { prettyModel } from "../../lib/models.ts";
import { homeOf, isChat, wsKey, wsName } from "../../lib/projectView.ts";
import { contentRows, searchTerms, type ContentRow } from "../../lib/sidebarTree.ts";
import { conversationName } from "../../lib/workGroup.ts";
import type { WaitItem } from "../wait";
import { applyOrder } from "./modelOrder.ts";

/** 列表行上的点：等你 / 失败 / 在做 / 没有。 */
export type ConversationDot = "wait" | "failed" | "busy" | "none";

export type ConversationRow = {
  /** 稳定的行键（排序记忆、React key）：`agent:<id>` 或 `team:<workId>`。 */
  key: string;
  kind: "agent" | "team";
  /** 对话的 agent（团队对话是 Leader）；用来画头像。 */
  agentId: string | null;
  /** 团队对话的工作组 id；普通对话为 null。 */
  workId: string | null;
  title: string;
  /** 已格式化好的时间（今天几点、昨天、周几、月-日）。 */
  timeText: string;
  /** 最近真实活动的完整 ISO 时间，空对话为创建时刻。 */
  activityAt: string;
  dot: ConversationDot;
  /** 点的状态词（悬停和读屏用）；没有点时为空。 */
  dotWord: string;
  pinned: boolean;
  /** 置顶记忆用的键（lib/pins 的 pinKey）。 */
  pinKey: string;
  route: string;
  archived: boolean;
  projectKey: string;
  projectName: string;
  /** 项目的路径，拖进这个项目的分组时用；不在项目里为空。 */
  projectPath: string;
  /** 能不能拖到别的项目里：只有普通对话，团队对话的 Leader 跟着它的轮。 */
  movable: boolean;
  /** 展示用模型名（如 Claude Opus 4.1）；没有模型时为空。 */
  modelLabel: string;
};

export type ConversationGroup = {
  /** `pinned`、`project:<项目键>`、`none`。 */
  key: string;
  kind: "pinned" | "project" | "none";
  name: string;
  /** 项目键（`kind` 为 project 时），不在项目里为 ""。 */
  projectKey: string;
  projectPath: string;
  rows: ConversationRow[];
};

export type ConversationListView = {
  /** 置顶 → 各项目 → 不在项目里；空组不出现。 */
  groups: ConversationGroup[];
  /** 已归档：放最底下，`collapsedByDefault` 为 true 时默认收起。 */
  archived: { rows: ConversationRow[]; count: number; collapsedByDefault: true };
  /** 「内容里有」：hub 在对话内容里找到的，已排除标题已命中的。 */
  contentRows: ContentRow[];
  /** 搜索词（拆开的），给高亮用。 */
  terms: string[];
  /** 没有可显示的行：`empty` 还没有对话；`no-match` 搜索后没有。 */
  empty: "empty" | "no-match" | null;
};

type SavedOrder = { rows: readonly string[]; groups: readonly string[] };

export type ConversationListInput = {
  agents: readonly (Agent & Pick<ListAgentsResponse["agents"][number], "session_domain" | "team_work_id" | "last_activity_at">)[];
  works: readonly Pick<Work, "id" | "title" | "repo" | "lead" | "created_at" | "updated_at" | "archived_at">[];
  /** 全部的轮和任务：用来认出执行者，和团队对话的在做 / 失败。 */
  runs: readonly { run: Pick<Run, "id" | "work_id" | "planner" | "status" | "landed" | "created_at"> & { config?: { team?: readonly string[] } }; tasks: readonly Pick<Task, "assignee" | "reviewer">[]; activity?: ExecutionActivity }[];
  /** 现在等你的事（lib 之外的 features/wait）：决定「等你」点。 */
  waits: readonly Pick<WaitItem, "kind" | "who" | "conversation">[];
  /** 正在做的 / 出错的 agent（来自 delivery、unread、agent.status，由页面组合算好）。 */
  busyAgentIds: ReadonlySet<string>;
  failedAgentIds: ReadonlySet<string>;
  /** 置顶的键（pinKey）。 */
  pinned: ReadonlySet<string>;
  order: SavedOrder;
  query: string;
  /** 当前打开的路由：等你的点在正看着的那一行不显示。 */
  currentRoute?: string;
  contentHits?: readonly SessionSearchHit[];
  now: number;
};

const pinOfAgent = (id: string) => "s:" + id;
const pinOfWork = (id: string) => "work:" + id;
const path = (...parts: string[]) => "#/" + parts.map(encodeURIComponent).join("/");

export { applyOrder, moveTo } from "./modelOrder.ts";

const DOT_WORD: Record<Exclude<ConversationDot, "none">, string> = { wait: "等你", failed: "失败", busy: "在做" };

/** 一行的点：等你 > 失败 > 在做；正看着的那一行不再提醒等你。 */
export function dotFor(state: { waiting: boolean; failed: boolean; busy: boolean; current: boolean }): ConversationDot {
  if (state.waiting && !state.current) return "wait";
  if (state.failed) return "failed";
  if (state.busy) return "busy";
  return "none";
}

/** 搜索：词都要在标题、项目名或附加文字里（模型、厂商）。 */
function matches(row: ConversationRow, text: string, terms: readonly string[]): boolean {
  if (!terms.length) return true;
  const hay = [row.title, row.projectName, text].join(" ").toLowerCase();
  return terms.every((t) => hay.includes(t));
}

export function toConversationListView(input: ConversationListInput): ConversationListView {
  const { agents, works, runs, waits, pinned, order, query, now } = input;
  const byId = new Map(agents.map((a) => [a.id, a]));
  const nowDate = new Date(now);

  const teamActivity = new Map<string, string>();
  for (const a of agents) {
    if (a.session_domain !== "team" || !a.team_work_id || !a.last_activity_at) continue;
    const previous = teamActivity.get(a.team_work_id);
    if (!previous || compareInstants(a.last_activity_at, previous) > 0) teamActivity.set(a.team_work_id, a.last_activity_at);
  }

  const workLeads = new Set<string>(works.map((w) => w.lead));
  const leadIds = new Set<string>(workLeads);
  for (const { run } of runs) if (run.planner) leadIds.add(run.planner);
  // 执行者：做过任务或评审任务、又不是哪个 Leader 的人。
  const executorIds = new Set<string>();
  for (const { tasks } of runs) {
    for (const t of tasks) {
      if (t.assignee) executorIds.add(t.assignee);
      if (t.reviewer) executorIds.add(t.reviewer);
    }
  }
  // 名字只在工作组里出现：单人对话用主题，还没主题时是「新对话」。
  const members = new Set(agents.filter((agent) => agent.session_domain === "team").map((agent) => agent.id));
  const isExecutor = (a: Agent) => !leadIds.has(a.id) && executorIds.has(a.id);

  const waitingAgents = new Set<string>();
  const waitingRoutes = new Set<string>();
  for (const w of waits) {
    waitingAgents.add(w.who.id);
    waitingRoutes.add(w.conversation.route);
  }

  const rows: { row: ConversationRow; text: string }[] = [];
  const agentRows: ConversationRow[] = [];

  for (const w of works) {
    const lead = byId.get(w.lead);
    const route = path("work", w.id);
    const own = runs.filter(({ run }) => run.work_id === w.id).sort((a, b) => Date.parse(b.run.created_at) - Date.parse(a.run.created_at));
    const latest = own[0]?.run;
    const activity = own.find(({run}) => run.status === "running" || run.status === "planning" || run.status === "paused" || run.status === "awaiting_approval")?.activity;
    const failed = !!latest && latest.status === "failed" && latest.landed == null;
    const project = w.repo ? wsName(w.repo) : "";
    const activityAt = teamActivity.get(w.id) ?? w.created_at;
    const row: ConversationRow = {
      key: `team:${w.id}`,
      kind: "team",
      agentId: lead?.id ?? null,
      workId: w.id,
      title: w.title?.trim() || (w.repo ? wsName(w.repo) : "") || "对话",
      timeText: listTime(activityAt, nowDate),
      activityAt,
      dot: "none",
      dotWord: "",
      pinned: pinned.has(pinOfWork(w.id)),
      pinKey: pinOfWork(w.id),
      route,
      archived: Boolean(w.archived_at),
      projectKey: w.repo ? wsKey(w.repo) : "",
      projectName: project,
      projectPath: w.repo || "",
      movable: false,
      modelLabel: lead?.model ? prettyModel(lead.model) : "",
    };
    if (!row.archived) {
      const waiting = waitingRoutes.has(route) || (!!lead && waitingAgents.has(lead.id));
      if (activity) {
        const word = activityWord(activity);
        row.dot = activity === "working" ? "busy" : activity === "stalled" ? "failed" : "wait";
        row.dotWord = word.word;
      } else {
        const busy = !!lead && input.busyAgentIds.has(lead.id);
        const bad = failed || (!!lead && input.failedAgentIds.has(lead.id));
        row.dot = dotFor({ waiting, failed: bad, busy, current: input.currentRoute === route });
      }
    }
    rows.push({ row, text: ["团队", lead?.plugin ?? ""].join(" ") });
  }

  for (const a of agents) {
    if (workLeads.has(a.id)) continue; // 团队对话已经是一行
    if (isExecutor(a)) continue;
    if (a.session_domain !== "solo") continue;
    const inProject = !isChat(a);
    const project = inProject ? wsName(homeOf(a)) : "";
    const route = path("s", a.id);
    const activityAt = a.last_activity_at ?? a.created_at;
    const modelLabel = a.model ? prettyModel(a.model) : "";
    const row: ConversationRow = {
      key: `agent:${a.id}`,
      kind: "agent",
      agentId: a.id,
      workId: null,
      title: conversationName(a, members),
      timeText: listTime(activityAt, nowDate),
      activityAt,
      dot: "none",
      dotWord: "",
      pinned: pinned.has(pinOfAgent(a.id)),
      pinKey: pinOfAgent(a.id),
      route,
      archived: !!a.archived_at,
      projectKey: inProject ? wsKey(homeOf(a)) : "",
      projectName: project,
      projectPath: inProject ? homeOf(a) : "",
      movable: !a.archived_at,
      modelLabel,
    };
    if (!row.archived) {
      row.dot = dotFor({
        waiting: waitingAgents.has(a.id) || waitingRoutes.has(route),
        failed: a.status === "error" || input.failedAgentIds.has(a.id),
        busy: input.busyAgentIds.has(a.id),
        current: input.currentRoute === route,
      });
    }
    agentRows.push(row);
    rows.push({ row, text: [a.name, modelLabel, a.plugin].join(" ") });
  }

  for (const { row } of rows) if (!row.dotWord) row.dotWord = row.dot === "none" ? "" : DOT_WORD[row.dot];

  const terms = searchTerms(query);
  const q = query.trim();
  const newest = (a: ConversationRow, b: ConversationRow) => compareInstants(b.activityAt, a.activityAt);
  const kept = rows.filter(({ row, text }) => matches(row, text.toLowerCase(), terms)).map(({ row }) => row).sort(newest);
  const live = applyOrder(kept.filter((r) => !r.archived), (r) => r.key, order.rows);
  const archivedRows = kept.filter((r) => r.archived);

  // 分组：置顶；项目（按各自最新一行的顺序，再按本机保存的顺序）；不在项目里最后。
  const pinnedRows = live.filter((r) => r.pinned);
  const byProject = new Map<string, ConversationGroup>();
  const none: ConversationGroup = { key: "none", kind: "none", name: "其他", projectKey: "", projectPath: "", rows: [] };
  const projects: ConversationGroup[] = [];
  for (const row of live) {
    if (row.pinned) continue;
    if (!row.projectKey) {
      none.rows.push(row);
      continue;
    }
    let g = byProject.get(row.projectKey);
    if (!g) {
      g = { key: `project:${row.projectKey}`, kind: "project", name: row.projectName, projectKey: row.projectKey, projectPath: row.projectPath, rows: [] };
      byProject.set(row.projectKey, g);
      projects.push(g);
    }
    g.rows.push(row);
  }
  const groups: ConversationGroup[] = [];
  if (pinnedRows.length) groups.push({ key: "pinned", kind: "pinned", name: "置顶", projectKey: "", projectPath: "", rows: pinnedRows });
  const orderedGroups =
    order.groups.includes(none.key) && none.rows.length
      ? applyOrder([...projects, none], (g) => g.key, order.groups)
      : [...applyOrder(projects, (g) => g.key, order.groups), ...(none.rows.length ? [none] : [])];
  groups.push(...orderedGroups);

  const shownAgents = new Set<string>();
  const listedAgents = new Set<string>();
  for (const r of [...live, ...archivedRows]) if (r.agentId) shownAgents.add(r.agentId);
  for (const r of agentRows) listedAgents.add(r.agentId!);
  const contents = q && [...q].length >= 2
    ? contentRows(input.contentHits ?? [], shownAgents).filter((r) => listedAgents.has(r.agentId))
    : [];

  const nothing = live.length === 0 && archivedRows.length === 0 && contents.length === 0;
  return {
    groups,
    archived: { rows: archivedRows, count: archivedRows.length, collapsedByDefault: true },
    contentRows: contents,
    terms,
    empty: nothing ? (q ? "no-match" : "empty") : null,
  };
}

export const DEFAULT_VISIBLE_ROWS = 3;

/** 分组默认最多显示前 N 条：当前打开的对话 > 有状态点的（等你/失败/在做）> 最新活跃。 */
export function selectGroupRows(
  rows: readonly ConversationRow[],
  opts: { currentRoute?: string; expanded: boolean; limit?: number },
): { rows: readonly ConversationRow[]; hiddenCount: number } {
  const limit = opts.limit ?? DEFAULT_VISIBLE_ROWS;
  if (opts.expanded || rows.length <= limit) {
    return { rows, hiddenCount: 0 };
  }
  const ranked = rows.map((row, index) => ({
    row,
    index,
    active: opts.currentRoute ? row.route === opts.currentRoute : false,
    attention: row.dot !== "none",
  }));
  ranked.sort((a, b) => {
    if (a.active !== b.active) return a.active ? -1 : 1;
    if (a.attention !== b.attention) return a.attention ? -1 : 1;
    return compareInstants(b.row.activityAt, a.row.activityAt) || a.index - b.index;
  });
  const picked = new Set(ranked.slice(0, limit).map((item) => item.row.key));
  return {
    rows: rows.filter((r) => picked.has(r.key)),
    hiddenCount: rows.length - limit,
  };
}
