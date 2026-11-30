// The v5 conversation list scenes (docs/design/v5 ARCHITECTURE §4.4): `v5-list` is prototype.html
// screen=list — three 「等你」 cards, 置顶, two projects, 不在项目里, a folded 已归档, one row each of
// 在做 / 等你 / 失败 / 空闲 and a very long title; `v5-list-calm` has nothing waiting.
import type { Agent } from "@bindings/Agent";
import type { HumanItem } from "@bindings/HumanItem";
import type { Work } from "@bindings/Work";
import { replacePinned } from "../lib/pins";
import { emptyHub } from "../views/Home.mock";
import { agent, ago, clone, planned, run, uid } from "./fixtures";
import type { MockState, Step } from "./MockBridge";

const HOME = "/Users/me";
const CROSS = `${HOME}/code/crossagents`;
const BLOG = `${HOME}/code/blog`;
const MIN = 1;
const DAY = 60 * 24;

type Scene = { state: MockState; script: Step[]; route: string };

const chat = (name: string, topic: string, minutesAgo: number, extra: Partial<Parameters<typeof agent>[0]> = {}) => {
  const dir = `${HOME}/.crossagents/chats/${name.toLowerCase()}`;
  return agent({ name, plugin: "claude", model: "claude-sonnet-5-5", role: "worker", cwd: dir, topic, createdMinutesAgo: minutesAgo, ...extra });
};
const inProject = (name: string, topic: string, project: string, minutesAgo: number, extra: Partial<Parameters<typeof agent>[0]> = {}) =>
  agent({ name, plugin: "claude", model: "claude-opus-5-5", role: "worker", cwd: project, topic, createdMinutesAgo: minutesAgo, ...extra });

const human = (init: Partial<HumanItem> & Pick<HumanItem, "id" | "from" | "text">): HumanItem => ({
  kind: "question", run_id: null, task_id: null, detail: null, options: [], default: null, timeout_at: null,
  status: "open", answer: null, answered_at: null, action: null, created_at: ago(5), ...init,
});

function base(): { state: MockState; agents: Agent[] } {
  const state = emptyHub();
  const long = "把 hub 的全部错误码整理成一张表，再逐条核对界面里对应的提示文案有没有写错、过时，或者能不能再短一点";
  const agents = [
    chat("Hana", "给周会起个名字", 20 * DAY),
    chat("Odo", long, 3 * DAY + 60),
    inProject("Quin", "上下文圆环为什么不实时", CROSS, 12 * MIN, { status: "running" }),
    inProject("Rae", "修首页闪烁", CROSS, 40 * MIN, { status: "error" }),
    inProject("Ines", "整理 hub 的错误码", CROSS, 3 * DAY),
    inProject("Bea", "写一篇多模型协作的复盘", BLOG, 4 * DAY + 90),
  ];
  const archived = [
    { ...chat("Old", "去年的旅行清单", 40 * DAY), archived_at: ago(30 * DAY) },
    { ...inProject("Pia", "试一下 Tauri 1 的升级", CROSS, 50 * DAY), archived_at: ago(45 * DAY) },
  ];
  state.agents.push(...agents, ...archived);
  return { state, agents };
}

export function listScene(): Scene {
  const { state } = base();
  const theo = inProject("Theo", "登录改成扫码配对", CROSS, 2 * DAY);
  const mira = inProject("Mira", "升级 Tauri 到 2.3", CROSS, 6 * 60);
  const lin = agent({ name: "Lin", plugin: "claude", model: "claude-sonnet-5-5", role: "worker", cwd: CROSS, createdMinutesAgo: 2 * DAY });
  const linRun = clone(lin, "qr", "running", CROSS);
  state.agents.push(theo, mira, lin, linRun);

  const work: Work = { id: uid(), title: "登录改成扫码配对", repo: CROSS, lead: theo.id, created_at: ago(2 * DAY), updated_at: ago(3) };
  state.works = [work];
  const team = run({ title: "扫码配对", request: "登录改成扫码配对", planner: theo, worker: lin, team: [lin], status: "running", plan: [planned("qr", "生成二维码", "生成配对二维码", "lin")], minutesAgo: 60 });
  team.work_id = work.id;
  team.repo = CROSS;
  const tauri = run({ title: "升级 Tauri 到 2.3", request: "升级 Tauri 到 2.3", planner: mira, worker: lin, team: [lin], status: "completed", plan: [planned("up", "升级依赖", "升级 Tauri", "lin")], minutesAgo: 8 * 60 });
  tauri.repo = CROSS;
  tauri.summary = "Tauri 升到 2.3，构建和启动检查都过了。";
  state.runs.push({ run: team, tasks: [] }, { run: tauri, tasks: [] });

  state.questions.push(
    human({ id: "q-expire", from: theo.id, run_id: team.id, text: "二维码多久过期？", options: ["2 分钟", "5 分钟"], created_at: ago(5) }),
    human({ id: "q-perm", from: linRun.id, run_id: team.id, action: "approval", options: ["允许", "拒绝"], text: "Lin 想要执行（安装依赖）：\npnpm add qrcode", created_at: ago(3) }),
  );
  return {
    state,
    route: "#/",
    // The team conversation is pinned on this device.
    script: [{ at: 50, act: () => replacePinned([`work:${work.id}`]) }],
  };
}

export function calmScene(): Scene {
  const { state } = base();
  return { state, route: "#/", script: [{ at: 50, act: () => replacePinned([]) }] };
}
