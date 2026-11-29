# v3 界面实现说明

原型见 `crossagents-v3.html` 与本目录截图，文案规则见 `README.md`。本文件说明 v3 在代码里**用什么名字**：后续任务（ui-chat / ui-work / ui-pages）只用这里列出的 token 和公共 class，不要再写死颜色、字号和圆角。

## 1. Token（`apps/gui/src/styles.css` 的 `:root`）

亮色写在 `:root`，暗色写在 `:root[data-theme="dark"]`，两套名字相同。主题由 `src/lib/theme.ts` 写到 `<html data-theme>`；「纸」「雾」「墨」只覆盖其中几项。

### 颜色

| token | 用途 | 原型里的名字 |
|---|---|---|
| `--ink` | 正文、主要图标 | `--ink` |
| `--ink-2` | 次要文字、空闲图标 | `--ink2` |
| `--ink-3` | 时间、分组标题、占位符 | `--ink3` |
| `--faint` | 虚线下划线、禁用 | `--faint` |
| `--ground` | 对话区和页面的底 | `--ground` |
| `--surface` | 卡片、输入框、选中行、顶栏 | `--surface` |
| `--side` | 图标栏、对话列表 | `--side` |
| `--line` / `--line-strong` | 1px 分隔线和输入框边 / 聚焦、按下 | `--line` |
| `--hover` / `--hover-soft` | 悬停底色（半透明，放在 `--side` 和 `--surface` 上都能用）/ 更轻的悬停，用于白底上的列表项、表格行 | `--hover` / `--hover2` |
| `--act` / `--act-h` / `--act-soft` / `--on-act` | 主按钮、链接、焦点、「在做」标记 / 悬停 / 浅底 / 主按钮上的字 | `--act*` |
| `--you` / `--you-soft` / `--you-line` / `--on-you` | 等你处理（待确认、待批准、待合并）：字和点 / 横条底 / 横条边 / 徽标上的字 | `--you*` |
| `--ok` | 完成 | `--ok` |
| `--back` | 退回、出错 | `--back` |
| `--wait` | 排队 | `--wait` |
| `--scrim` | 手机底部弹层后面的遮罩 | — |
| `--shadow-float` | 只给浮起来的东西用：菜单、抽屉、弹层 | — |
| `--av-1` … `--av-6` | 头像底色（白字） | `AV` |

旧名字 `--text --text-2 --muted --page --canvas --sidebar --border --border-strong --accent* --link --focus --warn*` 仍然有效，现在都指向上面的 v3 值，保证没改到的页面也换成 v3 配色。**新代码只用 v3 名字**。状态色的 `--ok-bg --ok-text --danger --danger-bg --danger-text --add --del` 和厂商色 `--claude --codex --codebuddy` 保留不变。

### 字号与字重

| token | 值 | 用在哪里 |
|---|---|---|
| `--fs-2xs` | 10px | 徽标数字 |
| `--fs-xs` | 11px | 手机 tabbar 文字 |
| `--fs-sm` | 12px | 分组标题、时间 |
| `--fs-meta` | 12.5px | chip、「过程」、状态词 |
| `--fs-ui` | 13px | 按钮、输入框、次要行 |
| `--fs-row` | 13.5px | 列表行、任务名 |
| `--fs-body` | 14px | 正文（`:root` 默认） |
| `--fs-title` | 15px | 顶栏标题、列表标题；手机列表行 |
| `--fs-ph-title` | 17px | 手机顶栏标题 |
| `--fs-h1` | 20px | 页面标题（待办、设置、工具） |
| `--fs-display` | 24px | 首页「新对话」 |
| `--fs-big` | 30px | 唯一的大数字（工作组进度） |
| `--lh-ui` / `--lh-prose` | 1.5 / 1.75 | 界面 / 回答正文 |
| `--fw-medium` / `--fw-strong` | 500 / 600 | 不用 700 |

字体：`--font-sans`（Inter + 系统中文字体）。原型用的是 Instrument Sans，但应用的 CSP 只允许本地字体，且本次不安装新依赖，所以用已经打包进来的 Inter 代替。代码用 `--font-mono`，只用于「过程」列表、命令和代码，**不用于小标签**。

### 间距与尺寸

| token | 值 |
|---|---|
| `--sp-1` `--sp-2` `--sp-3` `--sp-4` `--sp-5` `--sp-6` `--sp-8` | 4 8 12 16 20 24 32px |
| `--rail-w` | 56px，桌面图标栏 |
| `--list-w` | 264px，对话列表（原型宽度；实际宽度仍由 `--sidebar-width` 拖拽决定） |
| `--hdr-h` / `--ph-hdr-h` | 56px 桌面顶栏 / 52px 手机顶栏 |
| `--ctl-h` / `--ctl-h-sm` | 32px 按钮、搜索框、图标按钮 / 28px chip、分段选择 |
| `--col-w` | 720px，对话栏最大宽度 |
| `--page-w` | 840px，待办、设置、工具页的最大宽度 |

### 圆角

| token | 值 | 用在哪里 |
|---|---|---|
| `--radius-xs` | 4px | 小标签（如「中转」） |
| `--radius-sm` | 6px | 行、按钮、输入框、chip（全局 `button`、`input` 默认也是 6px） |
| `--radius` | 8px | 图标栏按钮、logo |
| `--radius-lg` | 10px | 等你处理的横条 |
| `--radius-xl` | 12px | 输入框外框、自己发的消息气泡 |
| `--radius-sheet` | 14px | 手机底部弹层的上沿 |
| `--radius-pill` | 999px | 尽量不用 |

## 2. 公共 class（`styles.css` 末尾「v3 shared pieces」）

| class | 是什么 | 修饰 |
|---|---|---|
| `.v3-ib` | 32px 只有图标的按钮，无边框，悬停变底色。必须带 `aria-label` 和 `title` | `.sm` 26px（行内用），`.on` 选中 |
| `.v3-btn` | 32px 文字按钮，1px 边框 | `.primary`：一个区域里唯一的主操作 |
| `.v3-chip` | 28px 选择器 / 开关（模型、项目） | — |
| `.v3-seg` | 分段选择，里面放 `<button>`，选中项加 `.on`（如「计划：手动 / 自动」） | — |
| `.v3-dot` | 7px 状态点，颜色表示状态，文字写在 `title` 里 | `.you` 等你、`.act` 在做、`.ok` 完成、`.back` 退回 / 出错；不加修饰是排队色 |
| `.v3-badge` | 图标上的数字（待办 3）。绝对定位，父元素要 `position: relative` | — |
| `.v3-st` | 状态词：排队、在做、检查、退回、完成 / 待批准等 | `.act` `.you` `.ok` `.back` |
| `.v3-gh` | 列表里的分组标题，前面可以放一个 15px 图标 | — |
| `.v3-tip` | 虚线下划线，说明它有悬停解释（解释写在 `title` 里） | — |
| `.v3-link` | 像链接一样的行内操作 | — |
| `.v3-ask` | 输入框上方等你处理的黄色横条：`<div class="q"><b>标题</b><span>一句补充</span></div>` 加按钮 | — |

规则：一个 class 最多一个修饰；尺寸和颜色只能来自 token。页面自己的 class 用自己的前缀（`.ca-chat-*`、`.ca-work-*`……），不要改上面这些。

## 3. 外框与对话列表（本任务已做）

- **桌面图标栏** `.ca-rail`（`src/App.tsx`、`src/shell/shell.css`）：56px 宽，图标按钮 `.ca-rail-btn` 40px，选中是白底加 1px 线；待办数字用 `.v3-badge`；底部是连接入口 `.ca-rail-conn`。
- **手机 tabbar** `.ca-tabbar` / `.ca-tab-btn`：图标加 11px 文字，选中用 `--ink`，数字用 `.v3-badge`。
- **对话列表** `src/shell/ConversationListPane.tsx`，桌面和手机共用：
  - 顶部 `.ca-conv-head`：标题「对话」，右边是「新对话」`.v3-ib`。手机上还有一个搜索图标 `.ca-conv-search-toggle`，点它才展开 `.ca-conv-controls.open`；桌面上搜索框一直显示。
  - 分组 `.ca-conv-group` 加 `.v3-gh`：先是「置顶」（前面是实心钉子），再按项目分组；没有项目的会话归在「独立会话」；最后是可以展开的「已归档」。
  - 行 `.ca-conv-row`，里面依次是：打开按钮 `.ca-conv-open`、头像 `.ca-conv-av`（工作组加 `.grp`，是圆角方块）、标题 `.ca-conv-name`、最多一个 `.v3-dot`、时间 `.ca-conv-time` 或置顶标记 `.ca-conv-pinned`。鼠标移上去时，时间换成钉子按钮 `.ca-conv-pin`；触屏上不显示钉子按钮。
  - 状态点：别的会话在等你确认，用 `.v3-dot.you`（悬停显示「待你确认」，当前打开的会话不显示）；出错用 `.back`，「出错」；在做用 `.act`，「在做」。空闲时什么都不显示。
  - 时间格式由 `src/lib/listTime.ts` 生成：今天显示 `12:48`，昨天显示「昨天」，一周内显示「周三」，更早显示 `11-24`。
- **置顶** `src/lib/pins.ts`：`usePinned()`、`togglePinned(key)`、`pinKey.session(id)`（`s:<id>`）、`pinKey.work(id)`（`work:<id>`），存在 localStorage 的 `crossagents.pinned`。旧的 `Sidebar.tsx` 也从这里取，不要再另写一套。`PinIcon`（`ConversationListPane.tsx` 导出）是统一的钉子图标，`filled` 表示已置顶，对话顶栏的置顶按钮也用它。

## 4. 给后续任务

- 对话顶栏用 `--hdr-h`，底色 `--surface`，下边一条 `--line`；对话区用 `--ground`，栏宽 `--col-w`。
- 置顶按钮：`<button class="v3-ib">` 里放 `<PinIcon filled={pinned} />`，点击调用 `togglePinned(pinKey.session(id))`。
- 等你处理的内容用 `.v3-ask`，颜色只能用 `--you*`；`--you` 不要用在别的地方。
- 状态词只用一个词，用 `.v3-st` 和对应修饰；不要用中点把几项信息串在一起，也不要在后面加「→」。
