/**
 * 对话列表的 view-model。
 *
 * 输入是 旧的 shell/ConversationListPane.tsx（已删） 现在用的 hub 数据，输出是分组和行：置顶、各项目、
 * 不在项目里、已归档（最底下，默认收起）。一行最多一个点：等你 / 失败 / 在做，空闲没有点。
 * 团队对话就是一行普通对话（路由暂时仍指向工作组页，第 3 轮再改）；执行者的对话不出现。
 * 纯函数：不 import React 和数据层运行时，now 作参数。
 */
import type { Agent } from "@bindings/Agent";
import type { RemoteNodeInfo } from "@bindings/RemoteNodeInfo";
import type { Run } from "@bindings/Run";
import type { SessionSearchHit } from "@bindings/SessionSearchHit";
import type { Task } from "@bindings/Task";
import type { Work } from "@bindings/Work";
import { listTime } from "../../lib/listTime.ts";
import { prettyModel } from "../../lib/models.ts";
import { homeOf, isChat, wsKey, wsName } from "../../lib/projectView.ts";
import { conversationName, workGroupMembers } from "../../lib/workGroup.ts";
import { CENTRE_MACHINE, contentRows, searchTerms, type ContentRow } from "../../lib/sidebarTree.ts";
import type { WaitItem } from "../wait/model.ts";
import { applyOrder } from "./modelOrder.ts";

export { CENTRE_MACHINE };

/** 列表行上的点（README §3.4）：等你 / 失败 / 在做 / 没有。 */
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
  /** 完整的 ISO 时间，给悬停用。 */
  updatedAt: string;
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
  machineKey: string;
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

export type MachineOption = { key: string; label: string };

export type ConversationListView = {
  /** 置顶 → 各项目 → 不在项目里；空组不出现。 */
  groups: ConversationGroup[];
  /** 已归档：放最底下，`collapsedByDefault` 为 true 时默认收起。 */
  archived: { rows: ConversationRow[]; count: number; collapsedByDefault: true };
  /** 机器筛选：只在有远程节点时给出，否则 null。 */
  machines: MachineOption[] | null;
  /** 「内容里有」：hub 在对话内容里找到的，已排除标题已命中的。 */
  contentRows: ContentRow[];
  /** 搜索词（拆开的），给高亮用。 */
  terms: string[];
  /** 没有可显示的行：`empty` 还没有对话；`no-match` 搜索或筛选后没有。 */
  empty: "empty" | "no-match" | null;
};

export type SavedOrder = { rows: readonly string[]; groups: readonly string[] };

export type ConversationListInput = {
  agents: readonly Agent[];
  works: readonly Pick<Work, "id" | "title" | "repo" | "lead" | "created_at" | "updated_at" | "archived_at">[];
  /** 全部的轮和任务：用来认出执行者，和团队对话的在做 / 失败。 */
  runs: readonly { run: Pick<Run, "id" | "work_id" | "planner" | "status" | "landed" | "created_at"> & { config?: { team?: readonly string[] } }; tasks: readonly Pick<Task, "assignee" | "reviewer">[] }[];
  nodes: readonly Pick<RemoteNodeInfo, "id" | "name" | "local">[];
  /** 中心电脑的名字（hub 的 hostname），没有时用「中心电脑」。 */
  hubName?: string;
  /** 现在等你的事（lib 之外的 features/wait）：决定「等你」点。 */
  waits: readonly Pick<WaitItem, "kind" | "who" | "conversation">[];
  /** 正在做的 / 出错的 agent（来自 delivery、unread、agent.status，由页面组合算好）。 */
  busyAgentIds: ReadonlySet<string>;
  failedAgentIds: ReadonlySet<string>;
  /** 置顶的键（pinKey）。 */
  pinned: ReadonlySet<string>;
  order: SavedOrder;
  query: string;
  /** "all" 或机器键。 */
  machine: string;
  /** 当前打开的路由：等你的点在正看着的那一行不显示。 */
  currentRoute?: string;
  contentHits?: readonly SessionSearchHit[];
  now: number;
};

const pinOfAgent = (id: string) => "s:" + id;
const pinOfWork = (id: string) => "work:" + id;
const path = (...parts: string[]) => "#/" + parts.map(encodeURIComponent).join("/");
const isRemote = (node?: string | null): node is string => {
  const v = node?.trim();
  return !!v && v.toLowerCase() !== "local" && v !== CENTRE_MACHINE;
};
const machineOf = (agent: { node?: string | null }) => (isRemote(agent.node) ? agent.node.trim() : CENTRE_MACHINE);

/** 是不是「对话」（而不是执行者或别的）：聊天目录、有标题，或由一个对话派生。 */
function isConversation(agent: Agent, byId: ReadonlyMap<string, Agent>): boolean {
  const seen = new Set<string>();
  for (let a: Agent | undefined = agent; a && !seen.has(a.id); ) {
    if (isChat(a) || a.topic) return true;
    seen.add(a.id);
    const by: unknown = (a.config as Record<string, unknown> | null)?.spawned_by_agent;
    a = typeof by === "string" ? byId.get(by) : undefined;
  }
  return false;
}

export { applyOrder, moveTo } from "./modelOrder.ts";

export const DOT_WORD: Record<Exclude<ConversationDot, "none">, string> = { wait: "等你", failed: "失败", busy: "在做" };

/** 一行的点：等你 > 失败 > 在做；正看着的那一行不再提醒等你。 */
export function dotFor(state: { waiting: boolean; failed: boolean; busy: boolean; current: boolean }): ConversationDot {
  if (state.waiting && !state.current) return "wait";
  if (state.failed) return "failed";
  if (state.busy) return "busy";
  return "none";
}

/** 搜索：词都要在标题、项目名或附加文字里（模型、厂商、机器）。 */
function matches(row: ConversationRow, text: string, terms: readonly string[], machine: string): boolean {
  if (machine !== "all" && row.machineKey !== machine) return false;
  if (!terms.length) return true;
  const hay = [row.title, row.projectName, text].join(" ").toLowerCase();
  return terms.every((t) => hay.includes(t));
}

export function toConversationListView(input: ConversationListInput): ConversationListView {
  const { agents, works, runs, nodes, waits, pinned, order, query, machine, now } = input;
  const hubName = input.hubName?.trim() || "中心电脑";
  const byId = new Map(agents.map((a) => [a.id, a]));
  const remoteNodes = nodes.filter((n) => !n.local);
  const machineName = (key: string) =>
    key === CENTRE_MACHINE ? hubName : (remoteNodes.find((n) => n.id === key || n.name === key)?.name ?? (isRemote(key) ? key : hubName));
  const nowDate = new Date(now);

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
  const members = workGroupMembers(works, runs);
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
    const mKey = lead ? machineOf(lead) : CENTRE_MACHINE;
    const route = path("work", w.id);
    const own = runs.filter(({ run }) => run.work_id === w.id).sort((a, b) => Date.parse(b.run.created_at) - Date.parse(a.run.created_at));
    const latest = own[0]?.run;
    const live = own.some(({ run }) => run.status === "running" || run.status === "planning");
    const failed = !!latest && latest.status === "failed" && latest.landed == null;
    const project = w.repo ? wsName(w.repo) : "";
    const updatedAt = w.updated_at || w.created_at;
    const row: ConversationRow = {
      key: `team:${w.id}`,
      kind: "team",
      agentId: lead?.id ?? null,
      workId: w.id,
      title: w.title?.trim() || (w.repo ? wsName(w.repo) : "") || "对话",
      timeText: listTime(updatedAt, nowDate),
      updatedAt,
      dot: "none",
      dotWord: "",
      pinned: pinned.has(pinOfWork(w.id)),
      pinKey: pinOfWork(w.id),
      route,
      archived: Boolean(w.archived_at),
      projectKey: w.repo ? wsKey(w.repo) : "",
      projectName: project,
      projectPath: w.repo || "",
      machineKey: mKey,
      movable: false,
      modelLabel: lead?.model ? prettyModel(lead.model) : "",
    };
    if (!row.archived) {
      const waiting = waitingRoutes.has(route) || (!!lead && waitingAgents.has(lead.id));
      const busy = live || (!!lead && input.busyAgentIds.has(lead.id));
      const bad = failed || (!!lead && input.failedAgentIds.has(lead.id));
      row.dot = dotFor({ waiting, failed: bad, busy, current: input.currentRoute === route });
    }
    rows.push({ row, text: ["团队", machineName(mKey), lead?.plugin ?? ""].join(" ") });
  }

  for (const a of agents) {
    if (workLeads.has(a.id)) continue; // 团队对话已经是一行
    if (isExecutor(a)) continue;
    if (!isConversation(a, byId) && !waitingAgents.has(a.id)) continue;
    const mKey = machineOf(a);
    const inProject = !isChat(a);
    const project = inProject ? wsName(homeOf(a)) : "";
    const route = path("s", a.id);
    const updatedAt = a.updated_at || a.created_at;
    const modelLabel = a.model ? prettyModel(a.model) : "";
    const row: ConversationRow = {
      key: `agent:${a.id}`,
      kind: "agent",
      agentId: a.id,
      workId: null,
      title: conversationName(a, members),
      timeText: listTime(updatedAt, nowDate),
      updatedAt,
      dot: "none",
      dotWord: "",
      pinned: pinned.has(pinOfAgent(a.id)),
      pinKey: pinOfAgent(a.id),
      route,
      archived: !!a.archived_at,
      projectKey: inProject ? wsKey(homeOf(a)) : "",
      projectName: project,
      projectPath: inProject ? homeOf(a) : "",
      machineKey: mKey,
      movable: !a.archived_at,
      modelLabel,
    };
    if (!row.archived) {
      row.dot = dotFor({
        waiting: waitingAgents.has(a.id) || waitingRoutes.has(route),
        failed: a.status === "error" || input.failedAgentIds.has(a.id),
        busy: input.busyAgentIds.has(a.id) || a.status === "running",
        current: input.currentRoute === route,
      });
    }
    agentRows.push(row);
    rows.push({ row, text: [a.name, modelLabel, a.plugin, machineName(mKey)].join(" ") });
  }

  for (const { row } of rows) row.dotWord = row.dot === "none" ? "" : DOT_WORD[row.dot];

  const terms = searchTerms(query);
  const q = query.trim();
  const newest = (a: ConversationRow, b: ConversationRow) => (Date.parse(b.updatedAt) || 0) - (Date.parse(a.updatedAt) || 0);
  const kept = rows.filter(({ row, text }) => matches(row, text.toLowerCase(), terms, machine)).map(({ row }) => row).sort(newest);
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
  const machineByAgent = new Map(agentRows.map((r) => [r.agentId!, r.machineKey]));
  const contents = q && [...q].length >= 2
    ? contentRows(input.contentHits ?? [], shownAgents).filter(
        (r) => listedAgents.has(r.agentId) && (machine === "all" || machineByAgent.get(r.agentId) === machine),
      )
    : [];

  const machines: MachineOption[] | null = remoteNodes.length
    ? [{ key: "all", label: "全部" }, { key: CENTRE_MACHINE, label: hubName }, ...remoteNodes.map((n) => ({ key: n.id, label: n.name }))]
    : null;

  const nothing = live.length === 0 && archivedRows.length === 0 && contents.length === 0;
  return {
    groups,
    archived: { rows: archivedRows, count: archivedRows.length, collapsedByDefault: true },
    machines,
    contentRows: contents,
    terms,
    empty: nothing ? (q || machine !== "all" ? "no-match" : "empty") : null,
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
    ts: Date.parse(row.updatedAt) || 0,
  }));
  ranked.sort((a, b) => {
    if (a.active !== b.active) return a.active ? -1 : 1;
    if (a.attention !== b.attention) return a.attention ? -1 : 1;
    if (b.ts !== a.ts) return b.ts - a.ts;
    return a.index - b.index;
  });
  const picked = new Set(ranked.slice(0, limit).map((item) => item.row.key));
  return {
    rows: rows.filter((r) => picked.has(r.key)),
    hiddenCount: rows.length - limit,
  };
}
