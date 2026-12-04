// Compact core scenarios for `npm run preview:mock` and `scripts/screenshot.mjs`.
import type { Work } from "@bindings/Work";
import { agent, ago, clone, devices, emptyHub, NOTES_REPO, REPO, team, uid } from "./fixtures";
import { fileDiff, planned, run, say, task, think, tool, transcript, turn } from "./transcriptFixtures";
import { MockBridge, type Step } from "./MockBridge";
import type { MockState } from "./mockState";
import { calmScene, listScene } from "./listScenes.mock";

export type Scenario = {
  key: string;
  label: string;
  hint: string;
  build: () => { state: MockState; script: Step[]; route: string };
};

export const UI_GALLERY_SCENARIO = "ui-gallery";
export const DEFAULT_SCENARIO = "running";

function oauthRun(status: "running" | "awaiting_approval" | "completed") {
  const state = emptyHub();
  const workId = uid();
  const { ada, rex, mia, sam } = team(workId);
  const plan = [
    planned("a", "OAuth 回调与校验", "实现 PKCE 回调路由", "rex"),
    planned("b", "Token 存储与刷新", "安全保存刷新令牌", "mia", ["a"]),
    planned("c", "登录页按钮与错误态", "接通后端并补齐状态提示", "rex", ["a"]),
  ];
  const r = run({ title: "OAuth 登录", request: "把邮箱登录补上 OAuth 登录，测试跑过。", planner: ada, worker: rex, team: [rex, mia, sam], status, plan, minutesAgo: 35 });
  const work: Work = { id: workId, title: "OAuth 登录", repo: REPO, lead: ada.id, team: [rex.id, mia.id, sam.id], team_permission: "default", created_at: ago(40), updated_at: ago(2) };
  r.work_id = work.id;
  state.works = [work];

  const rexA = clone(rex, "a", "idle", `${REPO}/.crossagents/worktrees/a`);
  const miaB = clone(mia, "b", status === "running" ? "running" : "idle", `${REPO}/.crossagents/worktrees/b`);
  const diffA = fileDiff("src/auth/oauth.ts", 0, [], ["export function verifyPkce(v: string) { return v.length > 16; }"]);
  const tasks = status === "awaiting_approval" ? [] : [
    task(r, plan[0], { status: "merged", assignee: rexA, template: rex, minutesAgo: 28, summary: "已实现 PKCE 校验", diffStat: "1 file, +12", checks: [{ command: "npm test", execution_id: "fixture-check-1", outcome: { kind: "started", pid: 123, root: { kind: "exited", code: 0 }, tree: "empty", completion: { kind: "finished" } }, output: "12 passed" }] }),
    task(r, plan[1], { status: status === "completed" ? "merged" : "running", assignee: miaB, template: mia, minutesAgo: 12, progress: status === "running" ? "正在写刷新锁" : undefined }),
    task(r, plan[2], { status: status === "completed" ? "merged" : "pending", template: rex, minutesAgo: 10 }),
  ];
  const t1 = turn({ input: "把邮箱登录补上 OAuth 登录，测试跑过。", minutesAgo: 35, took: 2, items: [think("拆成后端回调、Token 刷新、前端按钮三块。"), say("已提交方案，包含 3 个子任务。")], diff: diffA });
  MockBridge.withDiff(state, t1.turn.message_id, t1.diff);
  state.transcripts.set(ada.id, transcript(ada, [t1], 44_000));
  state.agents.push(ada, rex, mia, sam, rexA, miaB);
  state.runs.push({ run: r, tasks });
  state.runDiffs.set(r.id, diffA);
  if (status === "running") {
    state.questions.push({ id: uid(), kind: "question", from: ada.id, run_id: r.id, task_id: null, text: "OAuth 回调超时要设为几秒？", detail: null, options: ["10 秒", "30 秒"], default: null, timeout_at: null, status: "open", answer: null, answered_at: null, action: null, created_at: ago(3) });
  }
  return { state, script: [] as Step[], route: `#/work/${work.id}/${r.id}` };
}

function soloSession(withDiagram = false) {
  const state = emptyHub();
  const nova = agent({ name: "Nova", plugin: "claude", model: "claude-sonnet-4-5", status: "idle", cwd: NOTES_REPO, topic: withDiagram ? "NTC 管线" : "CLI --json 参数排查" });
  const body = withDiagram
    ? [
        "提示词模板要原样写进文件：",
        "",
        "````markdown",
        "## 输出格式",
        "```text",
        "结论：…",
        "```",
        "````",
        "",
        "```mermaid",
        "flowchart LR",
        '    A["离线压缩"] --> B["解析上传"]',
        '    B --> C["Shading"]',
        "```",
      ].join("\n")
    : "在 `crates/cli/src/main.rs` 中解析全局 `--json` 参数，文档已补充到 `docs/cli.md`。";
  const diff = fileDiff("crates/cli/src/main.rs", 10, ["    json: bool,"], ["    #[arg(long)]", "    json: bool,"]);
  const t1 = turn({
    input: withDiagram ? "画一下 NTC 的整条链路，再给我提示词模板。" : "看一下 `--json` 在哪里解析？",
    minutesAgo: 6,
    took: 1,
    items: withDiagram ? [say(body)] : [think("先看 CLI 入口文件。"), tool("Read crates/cli/src/main.rs", "read", { state: "terminal", outcome: { kind: "succeeded", evidence: { source: "vendor_completed", driver: "claude-native" } } }), say(body)],
    diff: withDiagram ? undefined : diff,
  });
  MockBridge.withDiff(state, t1.turn.message_id, t1.diff);
  state.agents.push(nova);
  state.transcripts.set(nova.id, transcript(nova, [t1], withDiagram ? 9_000 : 38_000));
  state.agentCommands = { [nova.id]: { commands: [{ name: "review", description: "检查未提交改动", kind: "command" }], known: true } };
  return { state, script: [] as Step[], route: `#/s/${nova.id}` };
}

function approvalScene() {
  const scene = soloSession();
  const nova = scene.state.agents[0];
  const history = scene.state.transcripts.get(nova.id)!;
  const key = { agent_id: nova.id, session_instance_id: `fixture-${nova.id}`, message_id: null, request_id: uid() };
  history.entries.push({
    kind: "approval", seq: ++history.last_seq, at: ago(2), title: "git status", request_kind: "execute",
    receipt: { key, resolution: { kind: "allowed", reason: "policy", scope: "once" }, delivery: { action: "allow", evidence: { kind: "written" } } },
    link: null,
  }, {
    kind: "approval", seq: ++history.last_seq, at: ago(1), title: "npm install", request_kind: "execute",
    receipt: { key: { ...key, request_id: uid() }, resolution: { kind: "denied", reason: "expired" }, delivery: { action: "deny", evidence: { kind: "unknown", reason: "write_unconfirmed" } } },
    link: null,
  });
  scene.state.questions.push({
    id: uid(), kind: "question", from: nova.id, run_id: null, task_id: null,
    text: `${nova.name} 想要执行（命令）：\n npm test`, detail: null,
    options: ["允许", "拒绝"], default: "拒绝", timeout_at: new Date(Date.now() + 180_000).toISOString(),
    status: "open", answer: null, answered_at: null, action: "approval", created_at: ago(0),
  });
  return scene;
}

function modelSearchScene() {
  const state = emptyHub();
  const claude = state.plugins.find((p) => p.name === "claude")!;
  claude.models = ["opus", "sonnet", "claude-opus-5"];
  claude.all_models = claude.models;
  const account = state.quota.accounts.find((a) => a.account.provider === "claude")!;
  state.quota.accounts = state.quota.accounts.filter((a) => a.account.provider !== "claude" || a === account);
  account.models = [
    { id: "opus", name: "Opus 5.5", description: "For complex work", context_window: null, speeds: [] },
    { id: "sonnet", name: "Sonnet 5.5", description: null, context_window: null, speeds: [] },
    { id: "claude-opus-5", name: "Opus 5", description: null, context_window: null, speeds: [] },
  ];
  return {
    state,
    route: "#/",
    script: [
      { at: 200, act: () => { localStorage.setItem("crossagents.mode", JSON.stringify("chat")); window.dispatchEvent(new CustomEvent("crossagents:mode", { detail: "chat" })); } },
      { at: 600, act: () => document.querySelector<HTMLButtonElement>('button[title="模型"]')?.click() },
      { at: 900, act: () => { const input = document.querySelector<HTMLInputElement>(".menu-search"); if (!input) return; Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, "claude opus"); input.dispatchEvent(new Event("input", { bubbles: true })); } },
      { at: 1100, act: () => { document.querySelector<HTMLInputElement>(".menu-search")?.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true })); } },
    ],
  };
}

function settingsScene() {
  const state = emptyHub();
  const ada = agent({ name: "Ada", plugin: "claude", model: "claude-opus-4-1" });
  state.agents.push(ada);
  state.devices = devices();
  state.notes = [
    { scope: "team", run_id: null, work_id: null, key: "ui-rules", text: "## 界面约定\n\n保持简洁。", author: ada.id, updated_at: ago(15) },
  ];
  state.localHub = {
    installed: true,
    running: true,
    url: "http://127.0.0.1:7878",
    hubId: "mock-hub-local",
    hostname: "dev-workstation",
    runningVersion: __BUILD__.version,
    bundledVersion: __BUILD__.version,
    updateAvailable: false,
  };
  return { state, script: [] as Step[], route: "#/settings/services" };
}

export const SCENARIOS: Scenario[] = [
  { key: "running", label: "工作组进行中", hint: "OAuth 多轮团队任务、状态、提问与变更统计", build: () => oauthRun("running") },
  { key: "home", label: "首页（新对话）", hint: "空白或已有账号的发起对话页", build: () => ({ state: emptyHub(), script: [], route: "#/" }) },
  { key: "session", label: "单人对话", hint: "推理、工具步骤、代码改动与 / 指令", build: () => soloSession(false) },
  { key: "work", label: "团队完成", hint: "任务已合并，准备落地或查看详情", build: () => oauthRun("completed") },
  { key: "approval", label: "权限审批", hint: "待审批、已决议与实际送达", build: approvalScene },
  { key: "review", label: "审批方案", hint: "等待人工审批的多任务计划", build: () => oauthRun("awaiting_approval") },
  { key: "settings", label: "设置页", hint: "我的连接、我的Hub、AI 服务与用量、偏好与关于", build: settingsScene },
  { key: "mobile", label: "移动端（对话与待办）", hint: "配合 --mobile 1 查看 390×844 适配", build: listScene },
  { key: "diagram", label: "回复里的图与代码块", hint: "Mermaid 流程图与嵌套代码块", build: () => soloSession(true) },
  { key: "model-search", label: "模型搜索", hint: "模型别名搜索与键盘选择", build: modelSearchScene },
  {
    key: "offline",
    label: "断开和有更新",
    hint: "顶部断开横幅与版本更新提示",
    build: () => {
      const scene = oauthRun("running");
      return { ...scene, state: { ...scene.state, remote: { phase: "offline", detail: "与 Hub 连接中断" }, update: { state: "available", current: __BUILD__.version, version: "9.9.9", size: 48_000_000, checked_at: new Date().toISOString() } } };
    },
  },
  { key: "list", label: "对话列表", hint: "顶部「等你」卡片与分组列表", build: listScene },
  { key: "list-calm", label: "对话列表（无待办）", hint: "没有待办时的干净对话列表", build: calmScene },
  { key: UI_GALLERY_SCENARIO, label: "基础组件", hint: "ui/ 原语状态总览", build: () => oauthRun("running") },
];
