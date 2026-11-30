import assert from "node:assert/strict";
import { test } from "node:test";
import type { HumanItem } from "@bindings/HumanItem";
import type { Run } from "@bindings/Run";
import { DEFAULT_POLICY, presetPolicy } from "../../lib/policy.ts";
import { doneWordFor, roundNumber, toWaitItems, visibleWaits, waitCount, waitResult, type WaitInput, type WaitRun } from "./model.ts";

const now = Date.parse("2026-11-01T12:00:00Z");
const at = (hour: number) => `2026-11-01T${String(hour).padStart(2, "0")}:00:00Z`;
const agents = [
  { id: "theo", name: "Theo", topic: "二维码登录" },
  { id: "lin", name: "Lin", topic: null },
];
const works = [{ id: "w1", title: "做登录页", lead: "theo" }];
const human = (id: string, extra: Partial<HumanItem> = {}): HumanItem => ({
  id, from: "theo", kind: "question", status: "open", text: "二维码多久过期？",
  run_id: null, task_id: null, detail: null, options: [], default: null,
  timeout_at: null, answer: null, answered_at: null, action: null, created_at: at(4), ...extra,
});
const run = (extra: Partial<Run> = {}): Run =>
  ({ id: "r1", planner: "theo", title: "登录页", status: "running", created_at: at(1), updated_at: at(10), note: null, work_id: null,
    base_branch: "main", landed: null, in_place: false, summary: null, config: { auto_approve: false, policy: DEFAULT_POLICY }, ...extra }) as Run;
const derive = (items: HumanItem[] = [], runs: WaitRun[] = [], extra: Partial<WaitInput> = {}) =>
  toWaitItems({ items, runs, agents, works, now, ...extra });

test("question: 一句话、选项、路由、对话标题", () => {
  const [item] = derive([human("q1", { options: ["30 分钟", "1 小时"], default: "30 分钟" })]);
  assert.equal(item.kind, "question");
  assert.equal(item.text, "Theo 问：二维码多久过期？");
  assert.deepEqual(item.options, ["30 分钟", "1 小时"]);
  assert.equal(item.defaultOption, "30 分钟");
  assert.equal(item.route, "#/s/theo/questions/q1");
  assert.deepEqual(item.conversation, { title: "二维码登录", route: "#/s/theo" });
  assert.deepEqual(item.who, { id: "theo", name: "Theo" });
  assert.equal(item.canWrite, true);
  assert.equal(item.doneWord, "已回答");
});

test("permission: 「Lin 要运行 …」，对话标题回落到名字；解析不出命令也有一句话", () => {
  const [a] = derive([human("p1", { from: "lin", action: "approval", options: ["允许", "拒绝"], text: "Lin 想要执行（写文件）：\npnpm add qrcode" })]);
  assert.equal(a.kind, "confirm");
  assert.equal(a.text, "Lin 要运行 pnpm add qrcode");
  assert.equal(a.conversation.title, "Lin");
  assert.equal(a.doneWord, "已允许");
  assert.equal(a.canWrite, false);
  const [b] = derive([human("p2", { from: "lin", action: "approval", text: "随便什么" })]);
  assert.equal(b.text, "Lin 要你确认：随便什么");
});

test("work 提案和预算也是确认；通知、已处理的不进", () => {
  const out = derive([
    human("w", { action: "work", text: "做登录页", detail: "详细请求" }),
    human("b", { action: "budget", text: "预算到了" }),
    human("n", { kind: "notice" }),
    human("done", { status: "answered" }),
    human("def", { status: "defaulted" }),
    human("dis", { status: "dismissed" }),
  ]);
  assert.deepEqual(out.map((i) => i.id), ["w", "b"]);
  assert.equal(out[0].text, "Theo 想开始：做登录页");
  assert.equal(out[0].detail, "详细请求");
  assert.equal(out[1].text, "Theo：预算到了");
});

test("未知 agent 用 id 当名字", () => {
  const [item] = derive([human("x", { from: "ghost" })]);
  assert.equal(item.who.name, "ghost");
  assert.equal(item.conversation.title, "ghost");
});

test("待批准的计划：只在策略要人批准时出现；有真正的审批条目时不重复", () => {
  const manual = run({ status: "awaiting_approval" });
  const [plan] = derive([], [{ run: manual, tasks: [] }]);
  assert.equal(plan.kind, "plan");
  assert.equal(plan.text, "第 1 轮的计划，等你批准");
  assert.equal(plan.doneWord, "已批准");
  assert.equal(plan.route, "#/s/theo");
  for (const preset of ["semi", "full"] as const) {
    const auto = run({ status: "awaiting_approval", config: { ...manual.config, policy: presetPolicy(preset) } });
    assert.deepEqual(derive([], [{ run: auto, tasks: [] }]), []);
  }
  const legacy = run({ status: "awaiting_approval", config: { ...manual.config, auto_approve: true } });
  assert.deepEqual(derive([], [{ run: legacy, tasks: [] }]), []);
  const tool = human("t", { action: "approval", run_id: manual.id, text: "Theo 想要执行（x）：\nls" });
  assert.deepEqual(derive([tool], [{ run: manual, tasks: [] }]).map((i) => i.id), ["t"]);
});

test("待合并的轮：做完、没合并；已合并、原目录里做的、其他状态都不是", () => {
  const done = run({ status: "completed", base_branch: "main" });
  const [merge] = derive([], [{ run: done, tasks: [] }]);
  assert.equal(merge.kind, "merge");
  assert.equal(merge.text, "第 1 轮做完了，等你合并");
  assert.equal(merge.doneWord, "已合并到 main");
  assert.equal(merge.since, at(10));
  assert.deepEqual(derive([], [{ run: { ...done, landed: { mode: "merge", by: "person", reference: "abc", at: at(11) } }, tasks: [] }]), []);
  assert.deepEqual(derive([], [{ run: { ...done, in_place: true }, tasks: [] }]), []);
  assert.deepEqual(derive([], [{ run: { ...done, nothing_to_land: true }, tasks: [] }]), []);
  for (const status of ["running", "failed", "paused", "cancelled", "planning"] as const) {
    assert.deepEqual(derive([], [{ run: run({ status }), tasks: [] }]), []);
  }
  assert.equal(derive([], [{ run: { ...done, base_branch: "dev" }, tasks: [] }])[0].doneWord, "已合并到 dev");
});

test("团队对话：轮号按同一个 work 的创建时间排；对话标题和路由用 work", () => {
  const first = run({ id: "a", work_id: "w1", status: "completed", created_at: at(1), updated_at: at(6) });
  const second = run({ id: "b", work_id: "w1", status: "completed", created_at: at(5), updated_at: at(9) });
  const runs = [{ run: second, tasks: [] }, { run: first, tasks: [] }];
  assert.equal(roundNumber(second, runs), 2);
  assert.equal(roundNumber(first, runs), 1);
  const out = derive([], runs);
  assert.deepEqual(out.map((i) => i.text), ["第 1 轮做完了，等你合并", "第 2 轮做完了，等你合并"]);
  assert.deepEqual(out[0].conversation, { title: "做登录页", route: "#/work/w1" });
  // 「看看」带上轮的 id，已在该工作组页时也真的切到那一轮。
  assert.equal(out[0].route, "#/work/w1/a");
  assert.equal(out[1].route, "#/work/w1/b");
});

test("work 标题为空时用 Leader 的对话标题；没有 planner 退到 run 页", () => {
  const blank = [{ id: "w1", title: "  ", lead: "theo" }];
  const [item] = derive([], [{ run: run({ work_id: "w1", status: "completed" }), tasks: [] }], { works: blank });
  assert.equal(item.conversation.title, "二维码登录");
  const [orphan] = derive([], [{ run: run({ planner: "", status: "completed" }), tasks: [] }]);
  assert.equal(orphan.conversation.route, "#/runs/r1");
});

test("最久的在前；pending_since 优先；坏时间排在 now 的位置；同一来源只出一次", () => {
  const q = human("q", { created_at: at(8) });
  const old = human("old", { created_at: at(2) });
  const bad = human("bad", { created_at: "not a time" });
  const manual = { ...run({ status: "awaiting_approval" }), pending_since: at(3) };
  const out = derive([q, old, q, bad], [{ run: manual, tasks: [] }]);
  assert.deepEqual(out.map((i) => i.id), ["old", "r1", "q", "bad"]);
  assert.equal(waitCount(out), 4);
});

test("visibleWaits：折叠与展开，坏 cap 用 3", () => {
  const list = [1, 2, 3, 4, 5];
  assert.deepEqual(visibleWaits(list), { items: [1, 2, 3], remaining: 2 });
  assert.deepEqual(visibleWaits(list, { expanded: true }), { items: list, remaining: 0 });
  assert.deepEqual(visibleWaits(list, { cap: 1 }), { items: [1], remaining: 4 });
  assert.deepEqual(visibleWaits(list, { cap: Number.NaN }).items, [1, 2, 3]);
  assert.deepEqual(visibleWaits(list, { cap: -2 }).items, []);
});

test("结果词：不到一分钟只有词，之后带等了多久；拒绝单独成词", () => {
  const item = { doneWord: "已回答", since: at(11) };
  assert.equal(waitResult({ ...item, since: new Date(now - 20_000).toISOString() }, now), "已回答");
  assert.equal(waitResult({ ...item, since: new Date(now - 5 * 60_000).toISOString() }, now), "已回答：5 分钟");
  assert.equal(waitResult(item, now), "已回答：1 小时");
  assert.equal(waitResult({ ...item, since: at(0) }, now), "已回答：12 小时");
  assert.equal(waitResult({ ...item, since: "2026-10-28T12:00:00Z" }, now), "已回答：4 天");
  assert.equal(waitResult({ ...item, since: "bad" }, now), "已回答");
  assert.equal(doneWordFor({ kind: "confirm", doneWord: "已允许" }, "拒绝"), "已拒绝");
  assert.equal(doneWordFor({ kind: "confirm", doneWord: "已允许" }, "允许"), "已允许");
  assert.equal(doneWordFor({ kind: "question", doneWord: "已回答" }, "拒绝"), "已回答");
  assert.equal(doneWordFor({ kind: "merge", doneWord: "已合并到 main" }), "已合并到 main");
});

test("执行者带 run_id 的问题和权限请求归到团队对话；名字取正文里的队友名", async () => {
  const { toConversationListView } = await import("../conversation-list/model.ts");
  const team = run({ id: "r9", work_id: "w1", status: "running" });
  const workers = [...agents, { id: "w-1a2b-a", name: "w-1a2b-a", topic: null }];
  const perm = human("pp", { from: "w-1a2b-a", run_id: "r9", task_id: "t1", action: "approval", options: ["允许", "拒绝"], text: "Lin 想要执行（写文件）：\npnpm add qrcode" });
  const ask = human("qq", { from: "w-1a2b-a", run_id: "r9", task_id: "t1" });
  const out = toWaitItems({ items: [perm, ask], runs: [{ run: team, tasks: [] }], agents: workers, works, now });
  assert.deepEqual(out.map((i) => i.conversation), [{ title: "做登录页", route: "#/work/w1" }, { title: "做登录页", route: "#/work/w1" }]);
  assert.equal(out[0].route, "#/s/w-1a2b-a/questions/pp");
  assert.equal(out[0].text, "Lin 要运行 pnpm add qrcode");
  assert.equal(out[0].who.name, "Lin");
  const leadAgent = { id: "theo", name: "Theo", topic: "二维码登录", home: "/p", cwd: "/p", config: {}, status: "idle", archived_at: null, node: null, plugin: "claude", model: null, created_at: at(1) } as never;
  const view = toConversationListView({
    agents: [leadAgent], works: [{ ...works[0], repo: "/p", created_at: at(1), updated_at: at(2) }], runs: [{ run: team as never, tasks: [] }],
    nodes: [], waits: out, busyAgentIds: new Set(), failedAgentIds: new Set(), pinned: new Set(), order: { rows: [], groups: [] }, query: "", machine: "all", now,
  });
  assert.equal(view.groups.flatMap((g) => g.rows)[0].dot, "wait");
});

test("doneWordFor 只认完整的「拒绝 / 不允许」", () => {
  assert.equal(doneWordFor({ kind: "confirm", doneWord: "已允许" }, "now"), "已允许");
  assert.equal(doneWordFor({ kind: "confirm", doneWord: "已允许" }, "不允许"), "已拒绝");
});

test("F4：执行者（克隆会话）提的普通问题，「X 问」里的 X 是队友名", () => {
  const clone = { id: "w-1a2b-a", name: "w-1a2b-a", topic: null, session_of: { id: "lin", name: "Lin", task_key: "t1" } };
  const out = toWaitItems({ items: [human("q", { from: "w-1a2b-a", text: "用哪个库？" })], runs: [], agents: [...agents, clone], works, now });
  assert.equal(out[0].text, "Lin 问：用哪个库？");
  assert.deepEqual(out[0].who, { id: "w-1a2b-a", name: "Lin" });
  // 没有 session_of 的普通对话不受影响。
  assert.equal(derive([human("q2")])[0].text, "Theo 问：二维码多久过期？");
});
