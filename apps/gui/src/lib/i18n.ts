// UI strings (docs/tasks/V6-GUI.md §7). `t(key, vars)` looks a key up in the current locale and
// fills `{name}` placeholders. Only zh-CN exists so far; the conversation list, Home.tsx, strips.tsx and
// the continuation parts of Run.tsx are moved over, the rest follow. Terms stay as they are in
// every locale: run, Planner, Worker, Reviewer, hub. i18n.test.ts checks that no key is missing.

const zhCN = {
  "common.clear": "清除",
  "common.more": "更多 ({n})",
  "common.less": "收起",
  "common.none": "无",

  "nav.usage": "用量",
  "nav.expertise": "专长",
  "nav.lessons": "排障记录",
  "nav.settings": "设置",

  "state.awaitingApproval": "待审批",
  "state.error": "出错",
  "state.done": "完成",

  "outcome.completed": "完成",
  "outcome.failed": "失败",
  "outcome.cancelled": "已取消",


  "quota.fleet": "号池 {ok}/{total} 可用",
  "quota.peekTitle": "账号号池状态",
  "quota.unlogged": "未登录",
  "quota.atRisk": "风控暂停",

  "hub.connected": "hub 已连接",
  "hub.connecting": "连接中…",
  "hub.offline": "未连接：{reason}",
  "hub.dev": "正在用开发构建的 hub，不是自带的 v{shipped}",
  "hub.devTitle": "{exe}\n换成自带的会重启 hub，正在跑的 agent 不受影响",
  "hub.useShipped": "换成自带的",
  "build.page": "界面 {tag}{dev}",
  "build.hub": "hub {tag}{dev}",
  "build.dev": "（开发构建）",
  "build.differs": "界面 {page} · hub {hub}",
  "hub.switching": "切换中…",

  "strip.needsYou": "需要你",
  "strip.doneCount": "{n} 个已完成",
  "strip.clearAll": "全部清除",
  "strip.dismiss": "不再提示 {name}",
  "strip.noTasks": "还没有任务",
  "strip.openRun": "run",
  "strip.continuationExhausted": "Leader 停下了",

  "continuation.forbidden": "需要写入权限才能改这一轮的设置。",

  "home.placeholder": "描述要做的事，比如：把登录页改成 OAuth，旧的密码登录保留",
  "home.chatHint": "单会话直接处理，可随时用 @ 协作；无需先选项目",
  "home.run": "工作组",
  "home.chatPlaceholder": "有什么可以帮你？输入 @ 点名协作者或模型",
  "home.model": "模型",
  "home.effort": "推理强度",
  "home.effortDefault": "默认",
  "home.defaultLogin": "默认登录",
  "home.noProject": "不选项目",
  "home.noProjectHint": "为本次对话创建独立目录",
  "home.send": "发送",
  "home.sendHint": "发送（Enter）",
  "home.chooseWorkspace": "选工作区",
  "home.pickFolder": "选择文件夹…",
  "home.lead": "Leader",
  "home.existing": "已有的",
  "home.noModels": "暂无可用模型，请检查智能体与账号。",
  "home.options": "选项",
  "home.permission": "权限",
  "home.start": "开始",
  "home.startHint": "发起（Enter）",

  "home.session": "会话",
  "home.newSession": "新对话",
  "home.newSessionHint": "总是新建一个，不复用现有的",
  "draft.filesTooBig": "图片太大，没能暂存；文本留着了",
  "draft.notKept": "这台机器不让暂存，离开本页会丢",
  "session.existing": "已有会话",
  "session.localCodex": "本地 Codex 会话",
  "session.importTag": "导入",
  "session.importTurns": "{n} 轮",
  "session.importHint": "点击发送即可导入历史并继续对话",
  "session.state.idle": "空闲",
  "session.state.busy": "占用中",
  "session.state.archived": "已归档",
  "session.state.other": "状态未知",
  "session.reason.busy": "{what}",
  "session.reason.busyFallback": "正被别的 run 或人占用",
  "session.reason.cannotMove": "该驱动不支持切换目录",
  "session.reason.unavailable": "现在不能用：{reason}",
  "session.hint.archived": "使用前会先恢复",
  "session.willRestore": "会先恢复",
  "session.loadFailed": "读不到已有会话：{error}",

  "plan.newWorkerFamily": "新建 · {family}",
  "worker.notLoggedIn": "未登录",
  "worker.notInstalled": "CLI 未安装",
  "worker.unknownPick": "认不出这个人选：{pick}",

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
