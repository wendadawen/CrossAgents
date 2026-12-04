import assert from "node:assert/strict";
import { test } from "node:test";
import { readFileSync } from "node:fs";
import type { SessionSearchHit } from "@bindings/SessionSearchHit";
import { CONVERSATION_ACTIVITY_TYPES } from "../../../../../packages/protocol/activity-types.ts";
import { conversationActivityAgent, type HubEvent } from "../../hubEvents.ts";
import { applyOrder, moveTo, selectGroupRows, toConversationListView, type ConversationListInput } from "./model.ts";

const now = Date.parse("2026-11-30T12:00:00");
const iso = (d: string) => new Date(d).toISOString();
type SessionAgent = ConversationListInput["agents"][number];
const agent = (id: string, extra: Partial<SessionAgent> = {}): SessionAgent =>
  ({ id, name: id, plugin: "claude", model: null, driver: null, name_source: "chosen", home: `/p/${id}`, cwd: `/p/${id}`, config: {}, status: "idle", session_domain: "solo", team_work_id: null, topic: id, archived_at: null,
    created_at: iso("2026-11-30T09:00:00"), updated_at: iso("2026-11-30T09:00:00"), last_activity_at: null, unguarded: false, delivery: { state: "idle", queued: 0 }, now: null, ...extra });
const base = (extra: Partial<ConversationListInput> = {}): ConversationListInput => ({
  agents: [], works: [], runs: [], waits: [], busyAgentIds: new Set(), failedAgentIds: new Set(),
  pinned: new Set(), order: { rows: [], groups: [] }, query: "", now, ...extra,
});
const titles = (v: ReturnType<typeof toConversationListView>) => v.groups.map((g) => [g.key, g.rows.map((r) => r.title)]);

test("the SSE activity projection uses the protocol values and the event's own agent", () => {
  const envelope = { seq: 1, id: "event", ts: "2026-11-30T16:17:00.000000001Z", schema: 1 };
  const owner = "agent-id";
  const message = { id: owner, message_id: "message" };
  const tool = { id: owner, tool_call_id: "tool" };
  const approval = { agent_id: owner, session_instance_id: "session", message_id: "message", request_id: "approval" };
  const request = { agent_id: owner, session_instance_id: "session", request_id: "request" };
  const active = [
    { ...envelope, type: "agent.input", data: { ...message, text: "input", queued: false } },
    { ...envelope, type: "agent.input_updated", data: { ...message, text: "updated" } },
    { ...envelope, type: "agent.input_withdrawn", data: message },
    { ...envelope, type: "agent.steered", data: { ...message, text: "steer" } },
    { ...envelope, type: "agent.steer_read", data: message },
    { ...envelope, type: "agent.turn_started", data: message },
    { ...envelope, type: "agent.output", data: { id: owner, stream: "text", text: "token" } },
    { ...envelope, type: "agent.tool_call", data: { ...tool, title: "tool", kind: null, status: "pending" } },
    { ...envelope, type: "agent.tool_call_updated", data: { ...tool, title: null, status: "completed" } },
    { ...envelope, type: "agent.tool_output", data: { ...tool, text: "output" } },
    { ...envelope, type: "agent.tool_detail", data: { ...tool, detail: { changes: [] } } },
    { ...envelope, type: "agent.tool_observed", data: { id: owner, key: { agent_id: owner, session_instance_id: "session", message_id: "message", vendor_call_id: "tool" }, started: true, title: "tool", kind: null, lifecycle: { state: "running" }, output_delta: null, detail_snapshot: null } },
    { ...envelope, type: "agent.turn_diff", data: { id: owner, diff: "" } },
    { ...envelope, type: "agent.permission", data: { id: owner, kind: "tool", title: "permission", decision: "allow" } },
    { ...envelope, type: "agent.approval_resolved", data: { id: owner, key: approval, kind: "tool", title: "permission", resolution: { kind: "allowed", reason: "policy", scope: "once" }, link: null } },
    { ...envelope, type: "agent.approval_delivered", data: { id: owner, key: approval, delivery: { action: "allow", evidence: { kind: "written" } }, link: null } },
    { ...envelope, type: "agent.compacted", data: { id: owner } },
    { ...envelope, type: "agent.turn_completed", data: { ...message, stop_reason: "end_turn" } },
    { ...envelope, type: "agent.tool_used", data: { id: owner, tool: "tool", ok: true } },
    { ...envelope, type: "agent.mcp_request", data: { key: request, tool: "whoami", lifecycle: { state: "pending" } } },
    { ...envelope, type: "agent.mcp_execution", data: { key: { request, execution_id: "execution" }, tool: "whoami", lifecycle: { state: "running" } } },
  ] satisfies HubEvent[];
  assert.deepEqual(new Set(active.map(event => event.type)), new Set(CONVERSATION_ACTIVITY_TYPES));
  for (const event of active) assert.equal(conversationActivityAgent(event), owner, event.type);
  assert.equal(conversationActivityAgent({ ...envelope, type: "agent.mcp_caller_disconnected", data: { key: request } }), undefined);
  assert.equal(conversationActivityAgent({ ...envelope, type: "agent.input_refused", data: { id: owner, message_id: "message", text: "no", reason: "no_active_turn" } }), undefined);
  assert.equal(conversationActivityAgent({ ...envelope, type: "agent.error", data: { id: owner, message: "error" } }), undefined);
  assert.equal(conversationActivityAgent({ ...envelope, type: "agent.session_started", data: { id: owner, session_id: "session" } }), undefined);
  assert.equal(conversationActivityAgent({ ...envelope, type: "agent.usage", data: { id: owner, used: 1, size: 100, cost_usd: null } }), undefined);
  assert.equal(conversationActivityAgent({ ...envelope, type: "agent.updated", data: { agent: agent(owner) } }), undefined);
  const item = {
    id: "question", kind: "question" as const, from: owner, run_id: null, task_id: null,
    text: "Proceed?", detail: null, options: [], default: null, timeout_at: null,
    status: "open" as const, answer: null, answered_at: null, action: null, created_at: envelope.ts,
  };
  assert.equal(conversationActivityAgent({ ...envelope, type: "human.asked", data: { item } }), undefined);
  assert.equal(conversationActivityAgent({ ...envelope, type: "human.answered", data: { item: { ...item, status: "answered", answer: "yes", answered_at: envelope.ts } } }), undefined);
  const state = readFileSync(new URL("../../state/hub.ts", import.meta.url), "utf8");
  const refreshEvents = state.split("const isAgentEvent =")[1].split("const isWorkEvent =", 1)[0].match(/"agent\.[a-z_]+"/g);
  assert.ok(refreshEvents?.length);
  assert.ok(CONVERSATION_ACTIVITY_TYPES.every(name => !refreshEvents!.includes(name)), "Activity events must use local updates instead of roster reloads");
});

test("分组：置顶、各项目、不在项目里；已归档单独在最底下默认收起；最新的在前", () => {
  const agents = [
    agent("a", { home: "/code/alpha", cwd: "/code/alpha", created_at: iso("2026-11-30T08:00:00") }),
    agent("b", { home: "/code/alpha", cwd: "/code/alpha", created_at: iso("2026-11-30T10:00:00") }),
    agent("c", { home: "/code/beta", cwd: "/code/beta", created_at: iso("2026-11-29T10:00:00") }),
    agent("chat", { home: "/h/.crossagents/chats/chat", cwd: "/h/.crossagents/chats/chat", created_at: iso("2026-11-30T11:00:00") }),
    agent("old", { archived_at: iso("2026-11-01T00:00:00"), home: "/code/alpha", cwd: "/code/alpha" }),
    agent("pin", { home: "/code/beta", cwd: "/code/beta" }),
  ];
  const v = toConversationListView(base({ agents, pinned: new Set(["s:pin"]) }));
  assert.deepEqual(titles(v), [["pinned", ["pin"]], ["project:/code/alpha", ["b", "a"]], ["project:/code/beta", ["c"]], ["none", ["chat"]]]);
  assert.deepEqual(v.archived.rows.map((r) => r.title), ["old"]);
  assert.equal(v.archived.collapsedByDefault, true);
  assert.equal(v.archived.count, 1);
  assert.equal(v.empty, null);
  assert.equal(v.groups[0].rows[0].pinned, true);
  assert.equal(v.groups[1].name, "alpha");
  assert.equal(v.groups[1].projectPath, "/code/alpha");
});

test("行：标题、时间文字、路由；单人对话没有主题时是「新对话」", () => {
  const v = toConversationListView(base({ agents: [agent("x", { topic: " 二维码 ", created_at: iso("2026-11-30T09:05:00") }), agent("y", { topic: null, name: "Mira" }), agent("z", { topic: "z", created_at: iso("2026-11-29T09:00:00") })] }));
  const rows = v.groups.flatMap((g) => g.rows);
  const x = rows.find((r) => r.agentId === "x")!;
  assert.equal(x.title, "二维码");
  assert.deepEqual(x.titleTarget, { kind: "soloTopic", agentId: "x", value: " 二维码 " });
  assert.equal(x.timeText, "09:05");
  assert.equal(x.route, "#/s/x");
  assert.equal(x.pinKey, "s:x");
  assert.equal(rows.find((r) => r.agentId === "z")!.timeText, "昨天");
  const y = rows.find((r) => r.agentId === "y");
  assert.equal(y?.title, "新对话");
  assert.deepEqual(y?.titleTarget, { kind: "soloTopic", agentId: "y", value: "" });
  // 单人对话不显示名字：没主题时是「新对话」；被别的对话招来的队员照旧叫名字。
  const chats = toConversationListView(base({ agents: [
    agent("n", { topic: null, name: "chat-sonnet", home: "/h/.crossagents/chats/n", cwd: "/h/.crossagents/chats/n" }),
    agent("m", { topic: null, name: "Mira", session_domain: "team", config: { spawned_by_agent: "n" }, home: "/h/.crossagents/chats/n", cwd: "/h/.crossagents/chats/n" }),
  ] })).groups.flatMap((g) => g.rows);
  assert.equal(chats.find((r) => r.agentId === "n")!.title, "新对话");
  assert.equal(chats.some((r) => r.agentId === "m"), false);
});

test("点：等你 > 失败 > 在做 > 无；正看着的行不再提醒等你；归档的没有点", () => {
  const agents = [agent("w"), agent("f"), agent("b"), agent("n"), agent("e", { status: "error" }), agent("r", { status: "running" }), agent("arch", { archived_at: iso("2026-11-01T00:00:00") })];
  const waits = [{ kind: "question" as const, who: { id: "w", name: "w" }, conversation: { title: "w", route: "#/s/w" } }];
  const input = base({ agents, waits, failedAgentIds: new Set(["f", "w"]), busyAgentIds: new Set(["b", "f", "w", "arch", "r"]) });
  const dots = (v: ReturnType<typeof toConversationListView>) => Object.fromEntries([...v.groups.flatMap((g) => g.rows), ...v.archived.rows].map((r) => [r.agentId, r.dot]));
  assert.deepEqual(dots(toConversationListView(input)), { w: "wait", f: "failed", b: "busy", n: "none", e: "failed", r: "busy", arch: "none" });
  assert.equal(dots(toConversationListView({ ...input, currentRoute: "#/s/w" })).w, "failed");
  const word = toConversationListView(input).groups.flatMap((g) => g.rows).find((r) => r.agentId === "w")!;
  assert.equal(word.dotWord, "等你");
});

test("没有对话标记也要出现：有等你的事的 agent", () => {
  const waits = [{ kind: "confirm" as const, who: { id: "q", name: "q" }, conversation: { title: "q", route: "#/s/q" } }];
  const v = toConversationListView(base({ agents: [agent("q", { topic: null })], waits }));
  assert.equal(v.groups.flatMap((g) => g.rows).length, 1);
});

test("团队对话是一行普通对话，路由仍指向工作组页；Leader 本身不重复出现", () => {
  const lead = agent("lead", { topic: "Leader 的话", session_domain: "team", team_work_id: "w1", last_activity_at: iso("2026-11-30T10:30:00") });
  const works = [{ id: "w1", title: "做登录页", repo: "/code/alpha", lead: "lead", created_at: iso("2026-11-30T07:00:00"), updated_at: iso("2026-11-30T10:30:00") }];
  const run = (id: string, status: import("@bindings/RunStatus").RunStatus, at: string, landed: import("@bindings/Landing").Landing | null = null, activity: import("@bindings/ExecutionActivity").ExecutionActivity = "working"): ConversationListInput["runs"][number] => ({ activity, run: { id, work_id: "w1", status, landed, created_at: iso(at) } });
  let v = toConversationListView(base({ agents: [lead], works, runs: [run("r1", "running", "2026-11-30T08:00:00")] }));
  const rows = v.groups.flatMap((g) => g.rows);
  assert.equal(rows.length, 1);
  assert.deepEqual([rows[0].kind, rows[0].title, rows[0].route, rows[0].projectName, rows[0].movable, rows[0].timeText, rows[0].dot], ["team", "做登录页", "#/work/w1", "alpha", false, "10:30", "busy"]);
  assert.equal(rows[0].pinKey, "work:w1");
  assert.deepEqual(rows[0].titleTarget, { kind: "workTitle", workId: "w1", value: "做登录页" });
  v = toConversationListView(base({ agents: [lead], works, runs: [run("r1", "running", "2026-11-30T08:00:00", null, "stalled")] }));
  assert.equal(v.groups[0].rows[0].dotWord, "卡住");
  v = toConversationListView(base({ agents: [lead], works, runs: [run("r1", "running", "2026-11-30T08:00:00", null, "retrying")] }));
  assert.equal(v.groups[0].rows[0].dotWord, "待重试");
  v = toConversationListView(base({ agents: [lead], works, failedAgentIds: new Set([lead.id]), runs: [run("r1", "running", "2026-11-30T08:00:00")] }));
  assert.equal(v.groups[0].rows[0].dot, "busy");

  v = toConversationListView(base({ agents: [lead], works, runs: [run("r1", "completed", "2026-11-29T08:00:00"), run("r2", "failed", "2026-11-30T08:00:00")] }));
  assert.equal(v.groups[0].rows[0].dot, "failed");
  v = toConversationListView(base({ agents: [lead], works, runs: [run("r1", "failed", "2026-11-30T08:00:00", { mode: "merge", by: "human", reference: "main", at: iso("2026-11-30T09:00:00") })] }));
  assert.equal(v.groups[0].rows[0].dot, "failed");
  v = toConversationListView(base({ agents: [lead], works, runs: [run("r1", "failed", "2026-11-30T08:00:00", { mode: "pr", by: "human", reference: "https://example.test/pull/1", at: iso("2026-11-30T09:00:00") })] }));
  assert.equal(v.groups[0].rows[0].dot, "failed");
  v = toConversationListView(base({ agents: [lead], works, runs: [run("r1", "failed", "2026-11-30T08:00:00")], waits: [{ kind: "merge", who: { id: "lead", name: "lead" }, conversation: { title: "做登录页", route: "#/work/w1" } }] }));
  assert.equal(v.groups[0].rows[0].dot, "wait");
  v = toConversationListView(base({ agents: [lead], works: [{ ...works[0], title: " ", repo: "" }] }));
  assert.equal(v.groups[0].rows[0].title, "对话");
  assert.deepEqual(v.groups[0].rows[0].titleTarget, { kind: "workTitle", workId: "w1", value: " " });
});

test("最近活动来自本组会话事件，元数据和其他组不改变时间或排序", () => {
  const at = (hour: number) => iso(`2026-11-30T${String(hour).padStart(2, "0")}:00:00`);
  const agents = [
    agent("lead", { session_domain: "team", team_work_id: "w1", last_activity_at: at(8) }),
    agent("member", { session_domain: "team", team_work_id: "w1", last_activity_at: at(10) }),
    agent("other", { session_domain: "team", team_work_id: "w2", last_activity_at: at(11) }),
    agent("solo", { home: "/code/alpha", last_activity_at: at(9), updated_at: at(12) }),
    agent("empty", { home: "/code/alpha", created_at: at(7), updated_at: at(12) }),
    agent("new-member", { session_domain: "team", team_work_id: "w1", created_at: at(12) }),
    agent("unowned", { session_domain: "team", team_work_id: null, last_activity_at: at(12) }),
    agent("wrong-domain", { home: "/code/alpha", session_domain: "solo", team_work_id: "w1", last_activity_at: at(12) }),
  ];
  const works = [
    { id: "w1", lead: "lead", title: "team", repo: "/code/alpha", created_at: at(7), updated_at: at(12) },
    { id: "w2", lead: "other", title: "other team", repo: "/code/alpha", created_at: at(6), updated_at: at(12) },
    { id: "empty", lead: "absent", title: "empty team", repo: "/code/alpha", created_at: at(6), updated_at: at(12) },
  ];
  const rows = toConversationListView(base({ agents, works })).groups[0].rows;
  assert.deepEqual(rows.map(({ key, activityAt, timeText }) => [key, activityAt, timeText]), [
    ["agent:wrong-domain", at(12), "12:00"],
    ["team:w2", at(11), "11:00"],
    ["team:w1", at(10), "10:00"],
    ["agent:solo", at(9), "09:00"],
    ["agent:empty", at(7), "07:00"],
    ["team:empty", at(6), "06:00"],
  ]);
});

test("同组成员按纳秒精度的真实活动聚合，删除成员后只读取仍存在的持久身份", () => {
  const earlier = "2026-11-30T00:17:00.123456788+08:00";
  const later = "2026-11-29T16:17:00.123456789Z";
  const agents = [
    agent("leader", { session_domain: "team", team_work_id: "w", last_activity_at: earlier }),
    agent("archived-member", { session_domain: "team", team_work_id: "w", last_activity_at: later, archived_at: iso("2026-11-30T10:00:00") }),
    agent("solo", { home: "/code/alpha", last_activity_at: earlier }),
  ];
  const works = [{ id: "w", lead: "leader", title: "Team", repo: "/code/alpha", created_at: earlier, updated_at: earlier }];
  const rows = (roster: SessionAgent[]) => toConversationListView(base({ agents: roster, works })).groups[0].rows;
  assert.deepEqual(rows(agents).map(row => [row.key, row.activityAt]), [["team:w", later], ["agent:solo", earlier]]);
  assert.equal(rows(agents.filter(a => a.id !== "archived-member")).find(row => row.key === "team:w")?.activityAt, earlier);
});


test("搜索：标题、项目、模型都能搜；多个词都要命中", () => {
  const agents = [
    agent("a", { topic: "二维码登录", home: "/code/alpha", cwd: "/code/alpha", model: "claude-opus-4-1" }),
    agent("b", { topic: "报表", home: "/code/beta", cwd: "/code/beta" }),
  ];
  const find = (extra: Partial<ConversationListInput>) => toConversationListView(base({ agents, ...extra })).groups.flatMap((g) => g.rows).map((r) => r.agentId);
  assert.deepEqual(find({ query: "二维码" }), ["a"]);
  assert.deepEqual(find({ query: "ALPHA" }), ["a"]);
  assert.deepEqual(find({ query: "opus" }), ["a"]);
  assert.deepEqual(find({ query: "beta" }), ["b"]);
  assert.deepEqual(find({ query: "二维码 beta" }), []);
  const none = toConversationListView(base({ agents, query: "没有这个" }));
  assert.equal(none.empty, "no-match");
  assert.equal(toConversationListView(base()).empty, "empty");
});

test("内容搜索：排除标题已命中的、只含列表里的对话、不够两个字不搜", () => {
  const hit = (agent_id: string, extra: Partial<SessionSearchHit> = {}): SessionSearchHit => ({ agent_id, agent_name: agent_id, cwd: "", archived: false, role: "user", snippet: `说了 ${agent_id}`, ts: "", seq: 1, message_id: "m1", ...extra });
  const agents = [agent("a", { topic: "二维码" }), agent("b", { topic: "报表" }), agent("hidden", { topic: null, session_domain: "team" })];
  const hits = [hit("a"), hit("b"), hit("hidden"), hit("gone")];
  const v = toConversationListView(base({ agents, query: "二维码", contentHits: hits }));
  assert.deepEqual(v.contentRows.map((r) => r.agentId), ["b"]); // a 的标题已命中，不重复；hidden 不是对话；gone 不在列表里
  const w = toConversationListView(base({ agents, query: "说了", contentHits: hits }));
  assert.deepEqual(w.contentRows.map((r) => r.agentId), ["a", "b"]);
  assert.equal(w.empty, null);
  assert.deepEqual(toConversationListView(base({ agents, query: "说", contentHits: hits })).contentRows, []);
  assert.deepEqual(toConversationListView(base({ agents, contentHits: hits })).contentRows, []);
  assert.deepEqual(w.terms, ["说了"]);
});

test("本机排序：新对话在最前，保存过的按位置；项目分组也按保存的顺序", () => {
  const agents = [
    agent("a", { created_at: iso("2026-11-30T08:00:00"), home: "/c/x", cwd: "/c/x" }),
    agent("b", { created_at: iso("2026-11-30T09:00:00"), home: "/c/x", cwd: "/c/x" }),
    agent("c", { created_at: iso("2026-11-30T10:00:00"), home: "/c/y", cwd: "/c/y" }),
    agent("d", { created_at: iso("2026-11-30T11:00:00"), home: "/c/x", cwd: "/c/x" }),
  ];
  const v = toConversationListView(base({ agents, order: { rows: ["agent:a", "agent:b"], groups: [] } }));
  assert.deepEqual(titles(v), [["project:/c/x", ["d", "a", "b"]], ["project:/c/y", ["c"]]]); // d 是新的，在最前
  const g = toConversationListView(base({ agents, order: { rows: [], groups: ["project:/c/y", "project:/c/x"] } }));
  assert.deepEqual(g.groups.map((x) => x.key), ["project:/c/y", "project:/c/x"]);
  const newGroup = toConversationListView(base({ agents, order: { rows: [], groups: ["project:/c/x"] } }));
  assert.deepEqual(newGroup.groups.map((x) => x.key), ["project:/c/y", "project:/c/x"]); // 新项目在前
});

test("applyOrder 和 moveTo：按拖动的目标位置重排", () => {
  assert.deepEqual(applyOrder(["a", "b", "c"], (x) => x, ["c", "a"]), ["b", "c", "a"]);
  const order = ["z", "a"];
  assert.deepEqual(moveTo(["a", "b", "c"], order, "c", 0), ["c", "a", "b", "z"]);
  assert.deepEqual(moveTo(["a", "b", "c"], [], "a", 2), ["b", "c", "a"]);
  assert.deepEqual(moveTo(["a", "b", "c"], [], "b", 1), null); // 没动
  assert.deepEqual(moveTo(["a", "b", "c"], [], "a", 99), ["b", "c", "a"]); // 超出按末尾
  assert.deepEqual(moveTo(["a", "b", "c"], [], "c", -5), ["c", "a", "b"]);
  assert.deepEqual(moveTo(["a", "b"], [], "nope", 0), null);
  assert.deepEqual(moveTo(["a", "b"], [], "a", Number.NaN), null);
});

test("持久身份决定会话列表，旧轮次及任务不影响单人会话", () => {
  const agents = [
    agent("lead"), agent("worker"), agent("rev"),
    agent("member", { session_domain: "team", team_work_id: "w1" }),
    agent("staged", { session_domain: "team" }),
  ];
  const runs = [{
    run: { id: "r", work_id: null, planner: "lead", status: "running" as const, landed: null, created_at: iso("2026-11-30T08:00:00") },
    tasks: [{ assignee: "worker", reviewer: "rev" }, { assignee: "lead", reviewer: null }],
  }];
  const v = toConversationListView(base({ agents, runs }));
  assert.deepEqual(v.groups.flatMap((g) => g.rows).map((r) => r.agentId).sort(), ["lead", "rev", "worker"]);
});

test("团队对话归档后进已归档区且空项目从侧边栏消失", () => {
  const lead1 = agent("lead1", { session_domain: "team", team_work_id: "w1", archived_at: iso("2026-11-30T11:00:00") });
  const lead2 = agent("lead2", { session_domain: "team", team_work_id: "w2" });
  const works = [
    { id: "w1", title: "旧团队", repo: "/code/empty-proj", lead: "lead1", created_at: iso("2026-11-29T07:00:00"), updated_at: iso("2026-11-30T08:00:00"), archived_at: iso("2026-11-30T11:00:00") },
    { id: "w2", title: "新团队", repo: "/code/live-proj", lead: "lead2", created_at: iso("2026-11-30T07:00:00"), updated_at: iso("2026-11-30T10:00:00") },
  ];
  const v = toConversationListView(base({ agents: [lead1, lead2], works, pinned: new Set(["work:w1"]), busyAgentIds: new Set(["lead1"]) }));
  assert.deepEqual(titles(v), [["project:/code/live-proj", ["新团队"]]]);
  assert.equal(v.archived.count, 1);
  assert.equal(v.archived.rows[0].key, "team:w1");
  assert.equal(v.archived.rows[0].workId, "w1");
  assert.equal(v.archived.rows[0].archived, true);
  assert.equal(v.archived.rows[0].dot, "none");
});

test("单人对话按真实活动排最新；「其他」分组默认在最后，拖动保存后可排到前面", () => {
  const agents = [
    agent("a", { home: "/code/alpha", cwd: "/code/alpha", created_at: iso("2026-11-29T08:00:00"), last_activity_at: iso("2026-11-30T11:30:00") }),
    agent("b", { home: "/code/alpha", cwd: "/code/alpha", created_at: iso("2026-11-30T10:00:00"), updated_at: iso("2026-11-30T12:00:00") }),
    agent("chat", { home: "/h/.crossagents/chats/chat", cwd: "/h/.crossagents/chats/chat", created_at: iso("2026-11-30T09:00:00") }),
  ];
  const def = toConversationListView(base({ agents, order: { rows: [], groups: ["project:/code/alpha"] } }));
  assert.deepEqual(titles(def), [["project:/code/alpha", ["a", "b"]], ["none", ["chat"]]]);

  const reordered = toConversationListView(base({ agents, order: { rows: [], groups: ["none", "project:/code/alpha"] } }));
  assert.deepEqual(titles(reordered), [["none", ["chat"]], ["project:/code/alpha", ["a", "b"]]]);
});

test("分组超过 3 条时默认折叠并优先保留当前路由、状态点和最新活跃对话", () => {
  const agents = [
    agent("r1", { home: "/code/p", cwd: "/code/p", created_at: iso("2026-11-30T11:00:00") }),
    agent("r2", { home: "/code/p", cwd: "/code/p", created_at: iso("2026-11-30T10:00:00") }),
    agent("r3", { home: "/code/p", cwd: "/code/p", created_at: iso("2026-11-30T09:00:00") }),
    agent("r4", { home: "/code/p", cwd: "/code/p", created_at: iso("2026-11-30T08:00:00") }),
    agent("r5", { home: "/code/p", cwd: "/code/p", created_at: iso("2026-11-30T07:00:00") }),
  ];
  const v = toConversationListView(base({ agents, busyAgentIds: new Set(["r4"]), currentRoute: "#/s/r5" }));
  const rows = v.groups[0].rows;
  const collapsed = selectGroupRows(rows, { currentRoute: "#/s/r5", expanded: false });
  assert.equal(collapsed.hiddenCount, 2);
  assert.deepEqual(collapsed.rows.map((r) => r.agentId), ["r1", "r4", "r5"]);

  const expanded = selectGroupRows(rows, { currentRoute: "#/s/r5", expanded: true });
  assert.equal(expanded.hiddenCount, 0);
  assert.equal(expanded.rows.length, 5);
});

test("modelLabel 格式化 agent 与团队 Leader 的模型名，未设置时为空", () => {
  const lead = agent("lead", { session_domain: "team", team_work_id: "w1", model: "claude-opus-4-1" });
  const a = agent("a", { model: "gpt-5.3-codex" });
  const b = agent("b", { model: null });
  const works = [{ id: "w1", title: "团队任务", repo: "/code/alpha", lead: "lead", created_at: iso("2026-11-30T07:00:00"), updated_at: iso("2026-11-30T10:30:00") }];
  const rows = toConversationListView(base({ agents: [lead, a, b], works })).groups.flatMap((g) => g.rows);
  assert.equal(rows.find((r) => r.key === "team:w1")!.modelLabel, "Opus 4.1");
  assert.equal(rows.find((r) => r.agentId === "a")!.modelLabel, "GPT 5.3 Codex");
  assert.equal(rows.find((r) => r.agentId === "b")!.modelLabel, "");
});
