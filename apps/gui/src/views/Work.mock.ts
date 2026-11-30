// Mock data for a work group (docs/tasks/G1.md): one conversation with Ada across three rounds,
// each round a run of its own. The first landed, the second did not and the third is stacked on
// it, so the 各轮 pane shows all three outcomes; the conversation never changes page.

import type { Agent } from "@bindings/Agent";
import type { Landing } from "@bindings/Landing";
import type { PlannedTask } from "@bindings/PlannedTask";
import type { Run } from "@bindings/Run";
import type { RunDetail } from "@bindings/RunDetail";
import type { RunStatus } from "@bindings/RunStatus";
import type { Task } from "@bindings/Task";
import type { Work } from "@bindings/Work";
import { emptyState, type MockState, type Step } from "../dev/MockBridge";
import { NOTES_REPO, REPO, agent, ago, planned, run, say, task, team, think, tool, transcript, turn, uid } from "../dev/fixtures";
import { plugins } from "./Agents.mock";
import { quota, usage } from "./Usage.mock";

const DAY = 60 * 24;
/** A third project, so the scene has more than one place a work group can sit under. */
const SITE_REPO = "C:/work/site";
/** Work that belongs to no project here: no round has ever named its repo, so no project claims it. */
const LEDGER_REPO = "C:/work/ledger";

type RoundInit = {
  title: string;
  request: string;
  minutesAgo: number;
  status: RunStatus;
  branch: string;
  base: string;
  plan: PlannedTask[];
  landed?: Landing;
  summary?: string;
};

/** A round of the same work: a run whose `work_id` is the group's, in a worktree of its own. */
function round(work: Work, planner: Agent, init: RoundInit, worker: Agent, members: Agent[]): Run {
  const base = run({
    title: init.title,
    request: init.request,
    planner,
    worker,
    team: members,
    status: init.status,
    plan: init.plan,
    minutesAgo: init.minutesAgo,
  });
  return {
    ...base,
    // The lead is the group's own session, not a copy per round.
    planner: work.lead,
    work_id: work.id,
    branch: init.branch,
    base_branch: init.base,
    landed: init.landed ?? null,
    summary: init.summary ?? null,
    mode: { lead: "worktree", vcs: "git", owner: "hub", retain: "keep" },
    created_at: ago(init.minutesAgo + 1),
    updated_at: ago(Math.max(0, init.minutesAgo - 45)),
  };
}

/** One more work group for the sidebar: its work, and one round that names the project. */
function sideWork(init: {
  title: string;
  repo: string;
  lead: Agent;
  worker: Agent;
  members: Agent[];
  minutesAgo: number;
  status?: RunStatus;
  inPlace?: boolean;
}): { work: Work; detail: RunDetail } {
  const work: Work = {
    id: uid(),
    title: init.title,
    repo: init.repo,
    lead: init.lead.id,
    team: init.members.map((m) => m.id),
    created_at: ago(init.minutesAgo + 120),
    updated_at: ago(init.minutesAgo),
  };
  const base = round(
    work,
    init.lead,
    {
      title: init.title,
      request: `接着做「${init.title}」。`,
      minutesAgo: init.minutesAgo + 60,
      status: init.status ?? "completed",
      branch: `crossagents/work-${work.id.slice(0, 8)}`,
      base: "main",
      plan: [],
    },
    init.worker,
    init.members,
  );
  const run: Run = {
    ...base,
    repo: init.repo,
    ...(init.inPlace ? { in_place: true, mode: { lead: "in_place" as const, vcs: "none" as const, owner: "person" as const, retain: "keep" as const } } : {}),
  };
  return { work, detail: { run, tasks: [] } };
}

/** Three rounds of 登录与会话: landed, landed-nothing-yet, and one still running. */
export function workRounds(): { state: MockState; script: Step[]; route: string } {
  const { ada, rex, mia, sam } = team();
  const work: Work = {
    id: uid(),
    title: "登录与会话",
    repo: REPO,
    lead: ada.id,
    team: [],
    created_at: ago(DAY * 2 + 10),
    updated_at: ago(20),
  };

  const p1 = planned("a", "OAuth 回调与令牌交换", "实现 /auth/callback/{provider}：用授权码换 token，取用户信息，建立会话。", "rex", [], ["src/auth/**"]);
  const p2 = planned("a", "会话存储换 Redis", "SessionStore 换成 Redis 实现，接口不变；本地没有 Redis 时回落到内存。", "rex", [], ["src/auth/session.rs", "Cargo.toml"]);
  const p3 = planned("a", "深色模式的按钮对比度", "登录页在深色模式下按钮和背景对比不足，调整配色；OAuth 按钮的间距也收紧一点。", "mia", [], ["web/src/pages/login.css"]);

  const first = round(
    work,
    ada,
    {
      title: "OAuth 登录",
      request: "把登录页改成 OAuth（GitHub 和 Google），旧的密码登录保留。会话存储换成 Redis。",
      minutesAgo: DAY * 2,
      status: "completed",
      branch: "crossagents/oauth-login",
      base: "main",
      plan: [p1],
      summary: "OAuth 两个 provider 都通了，密码登录保留；会话存储还没动，留到下一轮。",
      landed: { mode: "merge", by: "Ada", reference: "9f2c1ab", at: ago(DAY * 2 - 50) },
    },
    rex,
    [rex, mia, sam],
  );
  const second = round(
    work,
    ada,
    {
      title: "会话迁到 Redis",
      request: "接着干：把会话存储从 SQLite 换到 Redis，本地没有 Redis 时回落到内存。",
      minutesAgo: DAY,
      status: "completed",
      branch: "crossagents/oauth-login-round-sessions",
      // Stacked on the first round's branch, which is why landing the third takes this one along.
      base: first.branch,
      plan: [p2],
      summary: "SessionStore 换成了 RedisStore，接口没变；`REDIS_URL` 没设置时回落到 MemoryStore。还没落地，下一轮接着它。",
    },
    rex,
    [rex, mia, sam],
  );
  const third = round(
    work,
    ada,
    {
      title: "深色模式对比度",
      request: "登录页在深色模式下按钮看不清，修一下对比度。顺便把 OAuth 按钮的间距调一下。",
      minutesAgo: 38,
      status: "running",
      branch: "crossagents/oauth-login-round-dark",
      base: second.branch,
      plan: [p3],
    },
    mia,
    [rex, mia, sam],
  );

  // More projects, so the sidebar shows work groups under each one: shop keeps its three newest
  // (the fourth waits behind 更多), notes and site have one each, and 旧账本迁移 has no round at
  // all, so no project claims it and it goes last, in 其他.
  const nova = agent({ name: "nova", plugin: "claude", model: "claude-sonnet-4-5", role: "worker", cwd: NOTES_REPO, profile: { display_name: "Nova", color: "violet" } });
  const ivy = agent({ name: "ivy", plugin: "codex", model: "gpt-5-codex", role: "worker", cwd: SITE_REPO, profile: { display_name: "Ivy", color: "amber" } });
  const paid = sideWork({ title: "支付回执邮件", repo: REPO, lead: ada, worker: rex, members: [rex, mia, sam], minutesAgo: 3 * 60, status: "completed" });
  const suggest = sideWork({ title: "搜索联想", repo: REPO, lead: ada, worker: mia, members: [rex, mia, sam], minutesAgo: DAY, status: "completed" });
  const invoice = sideWork({ title: "导出账单 CSV", repo: REPO, lead: ada, worker: rex, members: [rex, mia, sam], minutesAgo: DAY * 2, status: "completed" });
  const readme = sideWork({ title: "README 快速开始", repo: NOTES_REPO, lead: nova, worker: nova, members: [nova], minutesAgo: 5 * 60, status: "completed" });
  const homepage = sideWork({ title: "首页改版", repo: SITE_REPO, lead: ivy, worker: ivy, members: [ivy], minutesAgo: 90, status: "completed", inPlace: true });
  const ledger: Work = {
    id: uid(),
    title: "旧账本迁移",
    repo: LEDGER_REPO,
    lead: ada.id,
    team: [],
    created_at: ago(300),
    updated_at: ago(60),
  };

  const state: MockState = { ...emptyState(), plugins: plugins(), quota: quota(), usage: usage() };
  state.works = [work, paid.work, suggest.work, invoice.work, readme.work, homepage.work, ledger];
  state.agents.push(ada, rex, mia, sam, nova, ivy);
  ada.status = "running";

  const t1 = turn({
    input: first.request,
    minutesAgo: DAY * 2,
    took: 9,
    items: [
      think("先看现在的登录流程和会话存储在哪，再决定这一轮做到哪。"),
      tool("Read src/auth/mod.rs", "read"),
      tool("Read src/auth/session.rs", "read"),
      tool("Read web/src/pages/Login.tsx", "read"),
      say("回调、按钮、会话存储三块里，这一轮先做回调：`/auth/callback/{provider}` 两个 provider 共用一条路径，用户信息落在会话里。"),
      tool("plan_submit", "other", "completed"),
      say("做完了：GitHub 和 Google 都通，密码登录保留。会话存储留到下一轮。"),
    ],
  });
  const t2 = turn({
    input: second.request,
    minutesAgo: DAY,
    took: 7,
    items: [
      think("第二轮从第一轮的分支上接着走，不再从 main 开始。"),
      tool("Read src/auth/session.rs", "read"),
      tool("Edit src/auth/session.rs", "edit"),
      tool("Edit Cargo.toml", "edit"),
      say("SessionStore 换成了 RedisStore，接口没变。`REDIS_URL` 没设置时回落到 MemoryStore，本地开发不用装 Redis。"),
      say("这一轮没落地，改动留在自己的分支上；下一轮直接叠在上面。"),
    ],
  });
  const t3 = turn({
    input: third.request,
    minutesAgo: 38,
    running: true,
    items: [
      think("深色模式的问题是按钮底色和页面底色太接近，先把颜色变量找出来。"),
      tool("Read web/src/pages/login.css", "read"),
      tool("Edit web/src/pages/login.css", "edit", "in_progress"),
    ],
  });

  state.transcripts.set(ada.id, transcript(ada, [t1, t2, t3], 52_000));

  state.runs = [
    {
      run: first,
      tasks: [
        task(first, p1, {
          status: "merged",
          assignee: rex,
          template: rex,
          minutesAgo: DAY * 2 - 5,
          summary: "两个 provider 共用 /auth/callback/{provider}；令牌过期交给 SessionStore。",
          checks: [
            { command: "cargo test -p auth", exit_code: 0, passed: true, output: "test result: ok. 14 passed" },
            { command: "npm test", exit_code: 0, passed: true, output: "Tests: 32 passed" },
          ],
        }),
      ],
    },
    {
      run: second,
      tasks: [
        task(second, p2, {
          status: "merged",
          assignee: rex,
          template: rex,
          minutesAgo: DAY - 6,
          summary: "RedisStore 实现 SessionStore；没有 REDIS_URL 时回落 MemoryStore。",
          checks: [{ command: "cargo test -p auth", exit_code: 0, passed: true, output: "test result: ok. 16 passed" }],
        }),
      ],
    },
    {
      run: third,
      tasks: [
        task(third, p3, {
          status: "running",
          assignee: mia,
          template: mia,
          minutesAgo: 30,
          progress: "颜色变量改好了，在调按钮间距",
        }),
      ],
    },
    paid.detail,
    suggest.detail,
    invoice.detail,
    readme.detail,
    homepage.detail,
  ];
  state.runCost = {
    [first.id]: { run_id: first.id, slices: [], tokens: 184_000, cost_usd: 1.42, notes: [] },
    [second.id]: { run_id: second.id, slices: [], tokens: 96_000, cost_usd: 0.63, notes: [] },
    [third.id]: { run_id: third.id, slices: [], tokens: 41_000, cost_usd: 0.21, notes: [] },
  };

  return { state, route: `#/work/${work.id}`, script: [] };
}

/**
 * The work group the person reported from a real phone:
 * a title far wider than a phone, a round of six tasks two of which are done, a message the
 * orchestrator queued behind the running turn, and a reply carrying a long path, a long URL and
 * a long command, the kind of content that pushed the conversation sideways.
 */
export function workPhone(): { state: MockState; script: Step[]; route: string } {
  const scene = workRounds();
  const { state } = scene;
  const work = state.works![0];
  work.title = "关注 antigravity 的这个会话 089a4c07-4f2e 里提到的界面第一性原理重设计";
  const current = state.runs[2];
  current.run.title = "界面第一性原理重设计（Opus 设计）与 14 个体验问题";
  const [rex, mia, sam] = ["rex", "mia", "sam"].map((n) => state.agents.find((a) => a.name.toLowerCase() === n)!);
  const keys = ["design", "work-ui", "usage", "sidebar", "fixes", "mobile"];
  const plan = keys.map((k) => planned(k, `${k}：${k === "design" ? "写 v4 设计文档" : "按 v4 改界面"}`, "按 v4 做。", "mia", [], []));
  const who = [mia, rex, rex, sam, sam, mia];
  current.tasks = plan.map((p, i) =>
    task(current.run, p, { status: i < 2 ? "merged" : i < 4 ? "running" : "pending", assignee: i < 4 ? who[i] : undefined, template: who[i], minutesAgo: 30 - i }),
  );
  const lead = state.agents.find((a) => a.id === work.lead)!;
  const t = state.transcripts.get(lead.id)!;
  const running = t.turns[t.turns.length - 1];
  running.items = [
    ...running.items,
    say(
      "清掉，加了单测，现在在改前端对应的那一处，之后还要做工作组页重做：Leader 改名、删掉头部那条执行条，以及让「计划/合并」两个设置可以改，这一项要改 hub 接口。\n\n" +
        "改动在 `apps/gui/src/views/SessionComposer.tsx:326-336` 和 `crates/crossagents-hub/src/orchestrator/work_settings_and_landing_policy.rs`。\n\n" +
        "后面的 usage 和 sidebar 没法和 work-ui 同时做：几个任务都要改同一份文案表和演示场景文件，同时改会互相冲突，所以排成一个接一个。",
    ),
    tool("Bash npm --prefix apps/gui run typecheck && npm --prefix apps/gui test -- --test-name-pattern=conversation-list-search-and-move", "command", "completed"),
  ];
  const queued = turn({ input: "CrossAgents notices (things you asked to hear about): task #usage was handed to Yara and is waiting for review", from: { kind: "orchestrator", run_id: current.run.id }, minutesAgo: 1, items: [], queued: true });
  t.turns.push(queued.turn);
  t.delivery = { state: "turn", queued: 1 };
  return { ...scene, state };
}

/**
 * A teammate is one conversation: Rex's own chat, then each task he took as a segment of it,
 * marked 「#a 标题 · 完成」 where it began. Beside the work group there are one-person chats (one
 * with a topic, one still without) and an old execution session from before teammates did the
 * work themselves, which the list never shows. `focus`: open at the second round's segment.
 */
export function memberSegments(focus = false): { state: MockState; script: Step[]; route: string } {
  const scene = workRounds();
  const { state } = scene;
  const rex = state.agents.find((a) => a.name.toLowerCase() === "rex")!;
  const [first, second] = state.runs;
  const [t1] = first.tasks;
  const [t2] = second.tasks;
  const run = (index: number, started: number, ended: number | null, outcome: Task["runs"][number]["outcome"]) => ({
    index,
    started_at: ago(started),
    ended_at: ended === null ? null : ago(ended),
    outcome,
    agent: rex.id,
    message: null,
    note: null,
    retried: false,
  });
  t1.runs = [run(1, DAY * 2 - 6, DAY * 2 - 20, "reported"), run(2, DAY * 2 - 22, DAY * 2 - 30, "reported")];
  t2.runs = [run(1, DAY - 7, DAY - 25, "reported")];
  t1.worker_session = "sess-a";
  t2.worker_session = "sess-b";
  const from = (r: Run, t: Task) => ({ kind: "orchestrator" as const, run_id: r.id, task_id: t.id });
  state.transcripts.set(
    rex.id,
    transcript(rex, [
      turn({ input: "Cargo workspace 里哪些 crate 还在用 openssl？", minutesAgo: DAY * 3, took: 2, items: [tool("Grep openssl", "search"), say("只有 `auth` 和 `mailer` 还直接依赖 openssl，其余都走 rustls。")] }),
      turn({ input: "#a OAuth 回调与令牌交换：实现 /auth/callback/{provider}。", from: from(first.run, t1), minutesAgo: DAY * 2 - 6, took: 12, items: [tool("Read src/auth/mod.rs", "read"), tool("Edit src/auth/callback.rs", "edit"), say("回调写好了，GitHub 通过；Google 的 state 校验还差一步。")] }),
      turn({ input: "Google 的 state 没校验，补上再交。", from: from(first.run, t1), minutesAgo: DAY * 2 - 22, took: 6, items: [tool("Edit src/auth/callback.rs", "edit"), say("state 校验补上了，两个 provider 都有测试。")] }),
      turn({ input: "#a 会话存储换 Redis：SessionStore 换成 Redis 实现，接口不变。", from: from(second.run, t2), minutesAgo: DAY - 7, took: 15, items: [tool("Edit src/auth/session.rs", "edit"), tool("Edit Cargo.toml", "edit"), say("RedisStore 实现了 SessionStore；`REDIS_URL` 没设置时回落到 MemoryStore。")] }),
    ]),
  );
  // One-person chats: named by topic, else 新对话, and drawn with their vendor's mark.
  const chat = agent({ name: "chat-sonnet-4-5", plugin: "claude", model: "claude-sonnet-4-5", role: "worker", cwd: "/home/me/.crossagents/chats/c1", home: "/home/me/.crossagents/chats/c1", topic: "周报怎么写得短一点", createdMinutesAgo: 50 });
  const fresh = agent({ name: "chat-gpt-5-codex", plugin: "codex", model: "gpt-5-codex", role: "worker", cwd: "/home/me/.crossagents/chats/c2", home: "/home/me/.crossagents/chats/c2", createdMinutesAgo: 5 });
  // An execution session from before teammates did the work themselves: never listed.
  const old = agent({ name: "w-0a1b-a", plugin: "codex", model: "gpt-5-codex", role: "worker", cwd: `${REPO}/.crossagents/worktrees/a`, createdMinutesAgo: DAY * 2, sessionOf: { id: rex.id, name: rex.name, task_key: "a" } });
  state.agents.push(chat, fresh, old);
  // Every finished round merged, so the list shows conversations rather than merges waiting.
  for (const d of state.runs) if (d.run.status === "completed" && !d.run.landed) d.run.landed = { mode: "merge", by: "person", reference: "1d2e3f4", at: d.run.updated_at };
  state.transcripts.set(fresh.id, transcript(fresh, []));
  return { ...scene, route: focus ? `#/s/${rex.id}/segment/${t2.id}` : `#/s/${rex.id}` };
}
