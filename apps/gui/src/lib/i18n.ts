// UI strings. `t(key, vars)` looks a key up in the current locale and
// fills `{name}` placeholders. Only zh-CN exists so far; terms stay as they are in
// every locale: run, Planner, Worker, Reviewer, hub. i18n.test.ts checks that no key is missing.

const zhCN = {
  "plan.defaultTeammate": "默认队员",
  "plan.keepConversation": "接着聊",
  "plan.keepConversationTip": "接着队员现在的对话做，用它现在的模型和推理强度",

  "continuation.forbidden": "需要写入权限才能修改当前任务设置。",

  "home.greeting": "今天要做什么？",
  "home.placeholder": "描述想做的事，@ 引用文件，/ 调出指令，支持粘贴截图…",
  "home.runPlaceholder": "描述项目目标，Leader 会先拆解计划再协作推进…",
  "home.chatHint": "单会话直接处理，可随时用 @ 协作；无需先选项目",
  "home.chatPlaceholder": "有什么可以帮你？输入 @ 点名协作者或模型",
  "home.model": "模型",
  "home.effort": "Effort",
  "home.effortDefault": "Default",
  "home.speed": "Speed",
  "home.speedStandard": "Standard",
  "home.noProject": "不选项目",
  "home.noProjectHint": "为本次对话创建独立目录",
  "home.send": "发送",
  "home.sendHint": "发送（Enter）",
  "home.chooseWorkspace": "选工作区",
  "home.lead": "Leader",
  "home.noModels": "暂无可用模型，请检查智能体与账号。",
  "home.options": "选项",
  "home.permission": "权限",
  "home.start": "开始",
  "home.startHint": "发起（Enter）",

  "draft.filesTooBig": "图片太大，没能暂存；文本留着了",
  "draft.notKept": "这台机器不让暂存，离开本页会丢",
  "session.state.idle": "空闲",
  "session.state.busy": "占用中",
  "session.state.archived": "已归档",
  "session.state.other": "状态未知",
} as const;

export type Key = keyof typeof zhCN;
export type Dictionary = Record<Key, string>;

export const dictionaries: Record<string, Partial<Dictionary>> = { "zh-CN": zhCN };

let locale = "zh-CN";

/** Switches the language; unknown locales fall back to zh-CN. */
export function setLocale(next: string) {
  locale = dictionaries[next] ? next : "zh-CN";
}

/** The string for `key`, with `{name}` placeholders filled from `vars`. */
export function t(key: Key, vars?: Record<string, string | number>): string {
  const text = dictionaries[locale]?.[key] ?? zhCN[key] ?? key;
  return vars ? text.replace(/\{(\w+)\}/g, (m, name: string) => (name in vars ? String(vars[name]) : m)) : text;
}

/** Keys of zh-CN that `dict` does not have. */
export function missingKeys(dict: Partial<Dictionary>): Key[] {
  return (Object.keys(zhCN) as Key[]).filter((k) => typeof dict[k] !== "string");
}

/** Whether `key` exists. */
export const hasKey = (key: string): key is Key => key in zhCN;
