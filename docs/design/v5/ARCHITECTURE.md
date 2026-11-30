# v5 工程架构：多端统一、分层解耦、样式收敛、迁移顺序

> 本文只定规则和接入方式。概念、画面、token、组件名以同目录的 `README.md` / `tokens.css` / `prototype.html` 为准；本文提到组件时用 README §5 的组件名，名词和状态词用 README §3.1、§3.4 的。
> 数字由一次性脚本在 `crossagents/dcecb9c2-round-3dda3be8-arch` 分支上统计（2026-11-30），脚本不进仓库；第 3 节说明以后怎样每轮重新量。

---

## 0. 结论（一页）

**现状一句话：** 三端（桌面 Tauri、Android 包、PWA）已经是同一份前端代码，这是好底子；乱的是它上面三层——样式 9121 行叠加覆盖，页面组件自己取数据，平台判断散在各处。

| | 现状 | v5 目标 |
|---|---|---|
| 多端 | 一份代码三个构建目标，但「手机」靠 `phone.css`(577) + `mobile.css`(439) 最后加载去**覆盖**桌面规则 | 一套响应式布局：外壳按容器宽度分三档（≥ 1180 / 720–1179 / < 720），没有覆盖层；`phone.css`、`mobile.css` 归零 |
| 取值 | 颜色 352 处写死（hex 216 + rgb/hsl 136）、字号 540 处写死 px（21 种值）、间距 1454 处写死 px、断点 14 种 | `tokens.css` 是唯一取值来源，组件 CSS 只写 `var(--…)`；宽度条件只有两个数（720、1180），全部是容器查询 |
| 作用域 | 3232 个全局选择器，65 个在多个文件里重复定义 | 组件样式和组件放在一起，CSS Modules 自动隔离；全局只剩 tokens、基础排版、外壳布局三份 |
| 分层 | 79 个页面/外壳组件里 50 个直接 import `api`/`hub`/`session`，`.tsx` 里 161 处直接 `api.xxx(` | 数据层 → 纯函数 view-model（单测）→ 只吃 props 的展示组件 → 页面组合；只有页面组合这一层碰数据 |
| 平台 | `.tsx` 里 50 处直接判断平台（`matchMedia`/`useIsNarrow`/`useIsTouch`/`__TARGET__`/`getBridge()`/`remoteClient`） | 全部经过一个 `platform/` 适配层；组件只问「能力」，不问「我是哪个端」 |

**五条规则（以后评审照这五条看）：**
1. **一个取值来源。** 颜色、字号、间距、圆角、阴影、动效只在 `tokens.css` 里有数字；别处出现数字就是缺 token，去补 token，不就地写。
2. **一套布局。** 和原型一样用容器查询 `@container app`：外壳在 `frame.css` 里分三档（宽：列表｜对话｜面板；中：面板盖在对话上；窄：一次一屏），组件内部只在 720 一个容器断点上变。不写视口宽度媒体查询，不写「手机覆盖」。
3. **数据只在页面组合层取。** 展示组件不 import 数据层，只拿 props 和回调；「显示什么」由纯函数 view-model 算出并有单测。
4. **平台差异只经过 `platform/`。** 组件问 `can.terminal`、`input: touch` 这样的能力，不问 `android`；布局档（wide / medium / narrow）只给外壳和面板用。
5. **重建即删除。** 每页重建的同一个 PR 里删掉它的旧组件和旧样式；用第 3 节的指标做「只降不升」的守卫测试。

**迁移：** 第 0 轮打地基（看不出变化），之后按 README §2 功能去向表依次是：外壳 + 列表 + 等你（待办页、图标栏、底部标签栏删掉）→ 对话 + 新对话（信息栏、多栏并排删掉）→ 团队的工作进对话（工作组页、轮次侧栏删掉）→ 面板（底部终端、全局 Git 页删掉）→ 设置 → 收尾（`phone.css`、`mobile.css` 和其余旧 CSS 归零）。每轮能单独发版；按页硬切，不做长期并行开关；每页验收是和原型同名的 dev 场景 × {1440, 390 触屏} × {亮, 暗}，面板和列表另加 1024 宽。

**需要用户拍板的取舍（详见第 6 节）：**
1. 样式隔离用 CSS Modules（推荐）还是全局类名加前缀。
2. 新旧页面按页硬切（推荐）还是设置里加一个「新界面」开关并行一段时间。
3. 第 0 轮就让旧页面也换上新 token（推荐，整体先统一颜色和字号，旧页面局部可能难看几轮），还是旧页面保持原样直到被重建。

---

## 1. 现状

### 1.1 三端怎么出

| 端 | 构建 | 入口差异 | 桥 |
|---|---|---|---|
| 桌面（Tauri） | `vite build --mode tauri`，产物 `dist-tauri`（`apps/gui/src-tauri/tauri.conf.json`） | `main.tsx` 走 `installTauriBridge()` | `tauriBridge.ts`(258 行) 把 `window.crossagents` 接到 Rust 后端，token 不进页面 |
| Android | `vite build --mode android`，产物 `dist-android`，由 `apps/android/src-tauri`（另一个 Tauri 工程）打包；`apps/android/scripts/patch-android-manifest.mjs` 改原生层（键盘让位、`adjustResize`） | `__TARGET__ = "android"`：先配对（`remote/PairingGate.tsx`），再起 `App` | `remote/remoteBridge.ts` + `remote/nativeBridge.ts`（iroh 原生传输） |
| PWA | `vite build --mode pwa`，产物 `dist-pwa`，静态资源 `apps/gui/public-pwa/`（manifest、`sw.js`、图标） | 同 Android，`__TARGET__ = "web"`，用 wasm 传输 | `remote/remoteBridge.ts` + `remote/webrtc.ts` |
| mock 预览 | `vite --mode mock` | `dev/mock.tsx` 先装 `dev/MockBridge.ts`(2064 行) | 同一个 `window.crossagents` 接口 |

`vite.config.ts` 用 `mode` 决定 `__TARGET__`，再按目标换 CSP、viewport、wasm 桩。**所有端共用一个接口 `CrossAgentsBridge`（`bridge.d.ts`，330 行）**，端的差异表现为可选成员（`browser?`、`connection?`、`extensions?`、`terminalStart?`、`devHub?`、`remoteClient` 等）。这一层设计是对的，v5 保留不动。

### 1.2 样式：9121 行，后加载的覆盖先加载的

`main.tsx` 的加载顺序就是覆盖顺序：`fonts.css` → `styles.css` → `shell/shell.css` → `mobile.css` → `phone.css`（注释写明「Last: the phone layer overrides…」）。另有 20 个文件由各组件 import。

| 文件 | 行数 | 写死颜色 | 写死字号 | 写死间距 | @media |
|---|---:|---:|---:|---:|---:|
| `styles.css` | 3476 | 256（其中 130 在变量定义里） | 345 | 862 | 18 |
| `shell/shell.css` | 1530 | 3 | 12 | 85 | 5 |
| `phone.css` | 577 | 0 | 0 | 5 | 12 |
| `work.css` | 550 | 3 | 11 | 64 | 1 |
| `usage.css` | 517 | 0 | 0 | 15 | 1 |
| `mobile.css` | 439 | 12 | 15 | 42 | 1 |
| 其余 22 个 | 2032 | 78 | 157 | 381 | 9 |
| **合计** | **9121** | **352** | **540** | **1454** | **47** |

- **覆盖关系：** `phone.css` 有 33 个选择器、`mobile.css` 有 24 个选择器同时在别的文件里定义，专门用来改写桌面规则（如 `.composer-wrap` 在 `styles.css`、`mobile.css`、`phone.css` 三处都有）。全项目 65 个选择器在多个文件里重复定义。`mobile.css` 还重定义了 `:root` 和 `input`/`textarea`/`select` 这样的全局元素。
- **取值：** `styles.css` 开头已有 v3 的 token（`--ink*`、`--fs-*`、`--sp-*` 等，共 199 个变量定义，另有 `light-paper`/`light-mist`/`dark`/`ink` 四套主题覆盖），但只有 117 处字号用了 `var(--fs…)`，540 处仍是 px，共 21 种值（9、9.5、10、10.5 … 28）。
- **断点：** 14 种：759（18 处）、640、900（各 4）、560、720（各 2）、760、1260、1100、600、700、1120 等。v4 已定「手机只认 759」，但没收干净。
- **组件内联样式：** `.tsx` 里 94 处 `style={{…}}`，11 处写死颜色（`lib/theme.ts` 6、`PairingQr.tsx` 2 等）。
- **已有先例：** `ui/SettingRow.module.css` 是仓库里唯一一个 CSS Module，说明 Vite 现成支持，不用装东西。

### 1.3 数据获取和展示混在一起

- 数据层本身是干净的：`api.ts`(693) 是类型化客户端，`hub.ts`(636) 是事件流 + 共享资源缓存（`useSharedAgents`、`useWorks`、`useSharedQuestions`…），`session.ts`(422) 把事件折进对话记录。
- 问题在上层：`apps/gui/src` 根目录、`views/`、`shell/` 下 79 个 `.tsx` 里有 **50 个直接 import 数据层**；这些 `.tsx` 里 **161 处直接 `api.xxx(`**。最多的：`views/Network.tsx` 14、`views/Quota.tsx` 10、`views/Session.tsx` 9、`views/Run.tsx` 8、`views/Home.tsx` 8、`views/Expertise.tsx` 8、`views/Agents.tsx` 7。
- 大文件同时做取数、状态机、格式化和渲染：`views/Session.tsx` 1842 行（13 个 `useEffect`、16 个 `useState`），`views/Home.tsx` 1184，`views/Workspace.tsx` 1143，`views/Connection.tsx` 947。
- 好的一面：`lib/` 下已有约 100 个纯函数模块，大多带 `*.test.ts`（`conversation.ts`、`taskState.ts`、`listTime.ts`、`noticeStrip.ts`、`workGroups.ts`……）。它们就是 view-model 的雏形，只是没有按页面组织，页面也不只通过它们拿「要显示的东西」。
- 注意：`npm test` 只跑 `src/lib/*.test.ts` 和 `src/extensions/*.test.ts`（`apps/gui/package.json`），新目录下的测试要把这条 glob 扩大才会被跑到。

### 1.4 平台判断散落

| 判断 | 定义在 | 被直接用的地方 |
|---|---|---|
| 是否窄屏 `useIsNarrow()` | `lib/layout.ts`（`max-width: 759px`） | `App.tsx`、`views/Home.tsx`、`Session.tsx`、`SessionComposer.tsx`、`Settings.tsx`、`TodosView.tsx`；另有 19 个 `.tsx` 里共 67 处 `narrow` 分支 |
| 是否触屏 `useIsTouch()` / `isCoarsePointer()` | `lib/useInputMode.ts`、`lib/inputMode.ts` | `Home.tsx`、`SessionComposer.tsx`、`SessionMessage.tsx`、`lib/phoneViewport.ts` |
| 直接 `matchMedia(` | `lib/media.ts` | 另外 `lib/theme.ts`、`titlebar.tsx`、`lib/convSearch.ts`、`shell/AdaptiveSheet.tsx`、`ui/MoreMenu.tsx`、`remote/remoteBridge.ts` 各自再写一遍 |
| 构建目标 `__TARGET__` | `vite.config.ts` | `main.tsx`、`titlebar.tsx`、`remote/nativeBridge.ts` |
| 是否远程 / 有没有某个桥能力 | `getBridge()?.x`、`remoteClient` | 27 处 `getBridge()`；`remoteClient`/`isRemote` 类判断 `views/Home.tsx` 28 处、`views/Connection.tsx` 15 处、`shell/GlobalBanners.tsx` 6 处 |
| 键盘、可视高度 | `lib/phoneViewport.ts`（写 `--app-height`、`ca-keyboard`） | 只在 `main.tsx` 启动，样式在 `phone.css` |

`.tsx` 里合计 50 处直接做平台判断（不含 `dev/`）。

### 1.5 验收工具

- `dev/scenarios.ts`(1760 行) 已有 **153 个场景**，大多数围绕旧概念（run 页、工作组、右侧栏）。
- `scripts/screenshot.mjs` 支持 `--mobile 1`（触屏模拟，`pointer: coarse` 成立）；hub 的 `gui_screenshot` 工具有 `width/theme/route/scenario`，**没有触屏参数**，用它截 390 宽看到的是「窄的桌面」，不是手机。见 4.4。
- `lib/uxGuards.test.ts` 有 22 处断言直接匹配 `styles.css`/`mobile.css` 里的某条规则（例如「`.composer .bar` 必须 `nowrap`」）。删旧样式时这些断言要随页面一起删掉或改写成对新组件的断言。

---

## 2. 目标架构

### 2.1 分层

```
数据层         api.ts · hub.ts · session.ts · workspace.ts …（原样保留；hub 与 shared/hub-routes.json 不动）
   ↓ 只被「页面组合」调用
页面组合       features/<区域>/<Name>Page.tsx：取数据、调 view-model、把回调接到 api
   ↓ props
view-model     features/<区域>/model.ts：纯函数，输入 hub 数据，输出要显示的东西；单测覆盖
展示组件       features/<区域>/*.tsx（本区域专用）· ui/*（通用）：只吃 props，不取数据
   ↑ 能力
平台适配       platform/：端、输入方式、布局档、桥能力、视口与键盘
```

依赖方向只能向下，越层是评审时直接打回的问题：

- **数据层**：保留现有文件和位置（搬家只会制造 import 改动，不带来解耦）。允许小的增补（例如给某个 view-model 需要的资源加一个共享 hook），不改 hub 接口。
- **view-model**：纯 TypeScript，不 import React、不 import 数据层的运行时（只 import `@bindings` 类型），不读时间和环境——`now`、视角（`lib/perspective.ts`）等作为参数传入。输出是**已经能直接显示的东西**：按 README §6 文案规则写好的中文、格式化好的时间、README §3.4 的状态词（对话：在做 / 等你 / 失败；任务：排队 / 在做 / 检查 / 退回 / 完成 / 等你；计划和结尾卡：等你批准 / 已批准 / 等你合并 / 已合并到 main；AI 服务：可用 / 要登录 / 没装），**不输出 CSS 类名或颜色**。
  - 「界面只有对话一个主概念」是 view-model 的职责。hub 里仍有 work、run、task、question、permission，对话页的 view-model 把对话记录和它关联的团队工作折成**一条时间线**（消息、过程、「第 2 轮」分隔线、计划卡、结尾卡）加上钉在顶部的「第 N 轮」进度和输入框上方的「等你」卡片；展示组件只画这些条目。hub 不动，界面也不再长出工作组页和轮次侧栏。
  - 「等你」是跨对话的一个 view-model：把 question、permission、待批准的计划、待合并的轮汇成一组卡片，列表顶部和对话里输入框上方用同一份输出、同一个组件（README §2.5）。
  - `lib/` 里已有的纯函数直接被 view-model 调用；某个函数只服务于一个区域时，随该区域重建一起挪进 `features/<区域>/`。
- **展示组件**：只吃 props；动作是回调（`onSend`、`onApprove`、`onMerge`），不知道背后是哪个接口。可以有纯界面状态（展开 / 收起、悬停、输入框草稿），不能有数据状态（加载、重试、缓存）。
- **页面组合**：每个路由一个，薄：取数据（`useSharedAgents`、`useSession` …）→ 调 view-model → 渲染展示组件 → 把回调接到 `api`。一个页面组合超过约 200 行，说明 view-model 或展示组件该拆了。
- **平台适配**：见 2.3。

### 2.2 目录结构

```
apps/gui/src/
  styles/
    tokens.css        唯一取值来源（docs/design/v5/tokens.css 原样搬入，亮暗两套）
    base.css          元素级排版与重置：body、标题、正文、代码、链接、焦点环；只用 token
    frame.css         外壳的三档排法（容器查询，见 2.4）；唯一写 1180 的文件
  platform/
    index.ts          usePlatform()：端、输入方式、布局档、能力
    layout.ts         观测外壳容器宽度，给出布局档
    viewport.ts       可视高度与键盘（由 lib/phoneViewport.ts 迁入）
    breakpoints.ts    720 / 1180 两个常量（与 CSS 里的数字由守卫测试比对）
  ui/                 通用展示组件，不带业务名词（清单见 2.7）；每个 Foo.tsx + Foo.module.css
  features/
    conversation-list/   对话列表
    wait/                「等你」：跨对话汇总和卡片，被列表和对话共用
    conversation/        对话（新对话就是空的对话，不单独成区域）
    team/                交给团队的工作在对话里的部分：第 N 轮、任务行、计划卡、结尾卡
    panel/               面板：改动（含提交）、文件、终端、浏览器、扩展标签
    settings/            设置：通用、AI 服务、用量、连接与设备、网络、偏好与经验、扩展、关于
  app/
    AppShell.tsx · routes.ts   外壳与路由（由现 App.tsx、router.ts 收敛而来）
  api.ts hub.ts session.ts …   数据层，位置不变
  lib/                纯函数工具（保留；区域专用的随重建挪走）
  dev/                mock 与场景（保留）
```

区域与 README §3.2 的四种画面一一对应（对话列表、对话、面板、设置），另加两个被对话共用的部分（`wait`、`team`）。旧的 `views/`、`shell/`、根目录下的页面组件和 `*.css` 不移动，只在被重建时删除。目录本身就是进度条：第 6 轮结束时 `views/`、`shell/` 和根目录的 `*.css` 应该是空的。

### 2.3 平台适配层

`platform/` 对外只给一个钩子 `usePlatform()` 和少量非 React 的同名函数，返回：

- **布局档** `layout: "wide" | "medium" | "narrow"`，与 README §3.2 的三档一一对应（≥ 1180 / 720–1179 / < 720）。**量的是外壳容器的宽度**（`ResizeObserver` 看 `AppShell` 的根元素），不是窗口宽度，所以 JS 和 CSS 的 `@container app` 永远对同一个数得出同一档。
  - 为什么是三档而不是两档：三档之间不只是样式不同，**行为**也不同——`narrow` 是一次一屏的返回栈（列表 → 对话 → 面板，滑动返回、Android 返回键）；`medium` 的面板盖在对话上，要有遮罩、点遮罩和 Esc 关闭、焦点留在面板里；`wide` 面板并排，不拦焦点。这些只有 JS 能做，所以 JS 需要知道三档。
  - 谁能读：只有 `app/`（外壳、路由、返回栈）和 `features/panel` 的页面组合。展示组件不读它，展示上的差异交给 CSS。
- **输入方式** `input: "pointer" | "touch"`：用于**行为**不同的地方（悬停按钮 ↔ 长按菜单）。触控尺寸不靠它：`tokens.css` 已按 `pointer: coarse` 把 `--hit` 从 32 改成 44，组件只用 `var(--hit)`。
- **能力** `can.terminal`、`can.browser`、`can.connection`、`can.updates`、`can.pairing`……：由桥上可选成员推出来。**组件问能力，不问端。** 「Android 上没有终端」写成 `!can.terminal`，以后 PWA 有了终端不用改组件。
- **端** `target`：只给 `platform/` 内部和 `main.tsx` 用，业务代码不读。

规则：`matchMedia(`、`__TARGET__`、`getBridge()`、`remoteClient`、`isCoarsePointer`、`useIsNarrow`、`ResizeObserver`（看外壳宽度的那一个）只能出现在 `platform/`、`main.tsx`、数据层和 `remote/` 里；守卫测试统计其余地方的出现次数（第 3 节）。桥接本身（`tauriBridge.ts`、`remote/*`、`bridge.d.ts`）位置和接口不变。

### 2.4 一套响应式布局：容器查询，三档外壳，一个组件断点

照 `prototype.html` 的做法：外壳的根元素声明 `container: app / inline-size`，**所有宽度相关的规则都写成 `@container app (…)`，不写视口媒体查询**。

| 层 | 写在哪 | 能用的条件 | 做什么 |
|---|---|---|---|
| 外壳三档 | 只在 `styles/frame.css` | `@container app (max-width: 1179px)`、`(max-width: 719px)` | ≥ 1180：列表 280 ｜ 对话 ｜ 面板 480（打开时）；720–1179：列表 ｜ 对话，面板盖在对话上带遮罩；< 720：一次一屏，面板整屏，顶栏出现返回按钮 |
| 组件 | 各自的 `.module.css` | 只有 `@container app (max-width: 719px)` / `(min-width: 720px)` | README §5 列的两件事：任务行隐藏模型名、设置页从两栏变一栏；另有原型里随返回按钮出现的顶栏左边距、设置页顶栏这类同一断点上的微调。新增别的变化先改 README |
| 输入方式 | `tokens.css`，组件里少量 | `@media (pointer: coarse)`、`(hover: hover)` | `--hit` 32 → 44；悬停才出现的东西在触屏上的纯视觉处理。按输入方式切，不按宽度切 |
| 主题、动效 | 只在 `tokens.css` | `prefers-color-scheme`、`prefers-reduced-motion` | 换 token，组件不写 |

**为什么用容器查询而不是视口媒体查询：**
1. **量的是应用真正拿到的宽度。** 桌面窗口里有标题栏，将来可能有第二个窗口或被嵌进别的页面（扩展页、mock 预览框）；视口宽度和应用宽度不一定相等，容器宽度一定相等。
2. **手机排法不用模拟设备也能看到。** 原型的「手机 390」预览框、dev 场景、截图都只要把容器设成 390 宽，同一份代码就进入 `< 720` 档；视口媒体查询必须真的把窗口缩到 390 才生效。这让「每页四张截图」的验收更便宜、更可靠。
3. **和原型同一套写法**，原型里调好的排法可以原样搬进 `frame.css`，不用翻译。
4. 三端的 WebView 都支持（Windows WebView2、macOS 13 以上的 WKWebView、Android System WebView）。

**数字只有两个，各写一次，用测试绑住：** 720 和 1180。CSS 的 `@container` 条件里不能用自定义属性，所以 `tokens.css` 里的 `--bp-narrow`、`--bp-overlay-panel` 只是备查；真正生效的是 `frame.css` 和组件里写的字面量 `719px / 720px / 1179px`，以及 `platform/breakpoints.ts` 给 JS 用的常量。守卫测试读这三处，断言：`breakpoints.ts` 的两个数 = `tokens.css` 的 `--bp-*`；`frame.css` 只出现 719/720/1179/1180；其余 CSS 只出现 719/720；全项目没有 `@media (…width…)`。v4 的 759 / 760 不再是依据，随旧样式一起删掉。

键盘与安全区：`platform/viewport.ts` 写 `--app-height` 和键盘状态，`frame.css` 用 `env(safe-area-inset-*)`；Android 原生层的处理（`patch-android-manifest.mjs`）不变。

### 2.5 样式：放哪、作用域、取值

- **全局只有三份：** `tokens.css`、`base.css`、`frame.css`，在 `main.tsx` 按这个顺序加载。它们之间没有覆盖关系，只有「取值 → 元素 → 外壳排法」的分工。
- **组件样式和组件放在一起：** `Foo.tsx` 旁边的 `Foo.module.css`，由 CSS Modules 自动加作用域。一个组件不改别的组件的内部样式；要变体就给 props（README §5 的「变体」「状态」列），在自己的样式里写。
- **只用 token：** 组件 CSS 里颜色、字号、行高、字重、间距、圆角、阴影、时长、层级只能是 `var(--…)`（`--color-*`、`--text-*`、`--leading-*`、`--weight-*`、`--space-*`、`--radius-*`、`--shadow-*`、`--duration-*`/`--ease-*`、`--z-*`、`--hit`、尺寸类 `--sidebar-width` 等）。允许的字面量：`0`、`1px` 线宽、`100%`/`auto`/`fr` 这类布局值，以及 2.4 里的容器断点。缺值时先改 README §4 和 `tokens.css`，不就地写；README 的原则是「档位故意少，不加新档」。
- **主题只换 token**：暗色按 README §4 写两次（跟随系统 + `data-theme="dark"`），组件里不写 `[data-theme]`。
- **不写 `!important`，不写 ID 选择器，不选别的组件的类名，选择器嵌套不超过两层。**
- **`.tsx` 不写颜色和间距**：`style={{…}}` 只用于真正动态的值（进度百分比、额度条长度）。

### 2.6 命名

| 东西 | 规则 | 例 |
|---|---|---|
| 区域目录 | kebab-case，用 README §3.1 用户看到的名词，不用 hub 内部名词 | `conversation`、`panel`、`wait`（不叫 `run`、`work`、`session`、`tools`） |
| 组件 | 用 README §5 的组件名，不另起 | `WaitCard.tsx`、`RoundBar.tsx`、`PlanCard.tsx` |
| 页面组合 | `<Name>Page.tsx`，每个路由一个 | `ConversationPage.tsx`、`SettingsPage` 已被 README 用作组件名，页面组合叫 `SettingsRoute.tsx` |
| view-model | `model.ts`，导出 `toXxxView(input): XxxView` | `toConversationView`、`toWaitItems` |
| props 类型 | `<组件名>Props` | `WaitCardProps` |
| 样式 | 同名 `.module.css`，类名 camelCase | `TaskRow.module.css` → `.model` |
| 平台能力 | `can.<名词>`，不写端名 | `can.terminal` |
| 文案 | 写在 view-model 或展示组件里，遵守 README §6 | 「等你」「合并到 main」→「已合并到 main」 |

### 2.7 组件放哪、怎么复用

README §5 的组件（表中 36 行）按「有没有业务名词、被几个区域用」分到 `ui/` 和各区域：

| 放在 | 组件（README §5 名） |
|---|---|
| `ui/`（通用，props 只有文字、语义状态和回调） | Button、IconButton、Chip、Segmented、Switch、Menu、Avatar、StatusWord / Dot、CodeBlock、Banner、Toast、Tooltip |
| `app/` | AppShell |
| `features/conversation-list` | ConversationList、ConversationRow、GroupHeader |
| `features/wait` | WaitCard（列表顶部和对话输入框上方共用） |
| `features/conversation` | ConvHeader、AgentLabel、ContextRing、ProfilePopover、MessageYou、MessageAgent、ProcessFold、FileChanges、Composer（新对话 / 对话中两个变体） |
| `features/team` | RoundDivider、RoundBar、TaskRow、PlanCard、EndCard |
| `features/panel` | Panel、DiffView |
| `features/settings` | SettingsNav、SettingsPage、SettingRow、QuotaMeter |

复用规则：
- `ui/` 组件不 import `features/`，不出现业务名词（「轮」「任务」「合并」）；有业务名词的组件属于某个区域。
- 区域之间只通过区域的 `index.ts` 引用对方公开的组件和 view-model：`conversation-list` 和 `conversation` 用 `wait` 的 WaitCard，`conversation` 用 `team` 的条目；不 import 对方的内部文件。被第三个区域需要、又没有业务名词时，上提到 `ui/`。
- 组合靠 children 和插槽 props（行的「左边、标题、副行、右边」），不靠一个组件塞十几个布尔开关；变体和状态就是 README §5 表里那两列，不多加。
- 现 `ui/SettingRow.tsx`、`shell/AdaptiveSheet.tsx`、`TitleTip.tsx` 是 SettingRow、Menu（手机上从底部弹出）、Tooltip 的前身，重建时替换，不并存。
- README 之外的新组件，先进 README §5 和 `prototype.html`，再进代码。

---

## 3. 怎样删旧而不是覆盖

### 3.1 规则

1. **重建一页 = 在同一个 PR 里删掉这一页的旧组件、旧样式、旧场景断言。** 删 CSS 前对每个类名在 `apps/gui/src` 里 grep，只剩旧文件和要删的组件引用才删；还有别处用的，留给用它的那一页删。
2. **不允许新增任何覆盖旧样式的规则。** 新组件用 CSS Modules，天然不碰旧的全局类名；旧页面如果在新外壳里显示不对，改旧页面自己的样式或尽快重建它，不在新文件里写补丁。
3. **`phone.css`、`mobile.css` 只减不增。** 从第 0 轮起禁止往里加规则。
4. `lib/uxGuards.test.ts` 里绑在旧 CSS 上的断言，随对应页面删除；新页面的「不许回退」写成对 view-model 的单测或对新组件的守卫，不再用正则匹配 CSS 文本。
5. 旧路由在新页面接管后改成重定向（如 `#/work/…`、`#/runs/…` → Leader 的对话，`#/todos` → 列表，`#/git` → 面板「改动 → 提交」），第 6 轮统一删除。

### 3.2 指标（自动检查，只降不升）

第 0 轮加一个统计脚本（`apps/gui/scripts/ui-metrics.mjs`，只用 Node 自带模块）和一个守卫测试：脚本输出下表的数字，测试把数字和仓库里记录的上限（`docs/design/v5/metrics.json`）比较，**超过上限就失败；降了就要求同一个 PR 把上限改成新值**（棘轮）。每轮的 PR 描述贴「上一轮 → 这一轮」的数字。

| 指标 | 怎么量 | 现在 | 目标 |
|---|---|---:|---:|
| 旧 CSS 行数 | 除 `styles/*.css`、`*.module.css`、`fonts.css`、`dev/` 外所有 `.css` 的行数 | 8978 | 0 |
| 覆盖层行数 | `phone.css` + `mobile.css` | 1016 | 0 |
| 写死颜色 | `tokens.css` 以外 CSS 里的 `#hex`、`rgb()`、`hsl()`、`oklch()`、`color-mix()` 出现次数，加 `.tsx` 里的颜色字面量 | 352 + 11 | 0 |
| 写死字号 | `tokens.css` 以外 `font-size: Npx` 次数 | 540 | 0 |
| 写死间距 | `tokens.css` 以外 `padding/margin/gap` 里带 px 的声明数 | 1454 | 0（1px 线宽除外） |
| 宽度条件 | 全项目视口宽度 `@media (max/min-width…)` 次数；不同宽度值的个数；1180 出现在 `frame.css` 以外的次数 | 47；14 种；— | 0；2 种（720、1180，均为 `@container app`）；0 |
| 重复选择器 | 在两个及以上 CSS 文件里定义的选择器个数 | 65 | 0 |
| 组件直接取数据 | `app/`、`features/`、`ui/` 里 import 数据层的展示组件个数（页面组合除外）；旧目录里 import 数据层的 `.tsx` 个数 | —；50 | 0；0 |
| 组件直接调接口 | `*Page.tsx` 以外 `.tsx` 里 `api.xxx(` 次数 | 161 | 0 |
| 散落的平台判断 | `platform/`、`main.tsx`、`remote/`、数据层以外的 `matchMedia(`、`__TARGET__`、`getBridge()`、`remoteClient`、`useIsNarrow(`、`useIsTouch(`、`isCoarsePointer(` 次数 | 50 | 0 |
| 内联样式 | `.tsx` 里 `style={{` 次数 | 94 | 只留动态值（目标 ≤ 20） |

新目录（`app/`、`features/`、`ui/`、`styles/`、`platform/`）从第一天起就是 0，守卫测试对它们**直接断言为 0**；旧目录的数字用棘轮慢慢降。

### 3.3 每轮怎么量

1. 跑统计脚本，数字写进 PR 描述，和上一轮对比。
2. `npm test` 跑守卫（第 0 轮把 `package.json` 的测试 glob 扩到 `src/app/*`、`src/features/**`、`src/platform/*`、`src/ui/*`）。
3. 截图验收（4.3）。三样都齐，lead 才看合入。

---

## 4. 迁移顺序

### 4.1 每轮的内容

每轮都能单独发版；每轮结束时界面上没有半新半旧的同一页。「删除」一列按 README §2 功能去向表：去向是「对话里」「设置」的，旧入口在新位置接管时删除；去向是「去掉」的，在列出的那一轮删除，不留到最后。

| 轮 | 重建（README §5 组件） | 同时删除 | 发版后用户看到 |
|---|---|---|---|
| 0 地基 | `styles/`（tokens.css 搬入、base.css、frame.css 骨架）；`platform/`（包住 `lib/layout.ts`、`useInputMode`、`phoneViewport`、`media`）；`ui/` 的 Button、IconButton、Menu、Tooltip、StatusWord / Dot、Avatar；指标脚本 + 守卫 + 测试 glob；截图（4.3） | 已无人引用的残留；旧 `:root` 的硬编码值改成指向新 token（见取舍 3） | 几乎没有变化（若取舍 3 选「接上」，颜色和字号统一一次） |
| 1 外壳 + 列表 + 等你 | AppShell（三档）、ConversationList、ConversationRow、GroupHeader、WaitCard（列表顶部）、Banner | 左侧图标栏（`App.tsx` rail 段）、手机底部标签栏、待办页 `views/TodosView.tsx` 和 `#/todos`（→ 列表顶部「等你」）、待办角标（→「等你 3」）、`shell/ConversationListPane.tsx`、`ConvRowMenu.tsx`（→ Menu；上移下移改拖动）、`GlobalBanners.tsx`、不支持的功能页、`shell/shell.css` 对应段、`mobile.css`/`phone.css` 的外壳、列表、待办段 | 新的外壳和列表；手机打开就是列表，第一块是「等你」 |
| 2 对话 + 新对话 | ConvHeader、AgentLabel、ContextRing、ProfilePopover、MessageYou、MessageAgent、ProcessFold、FileChanges、CodeBlock、Composer（两个变体）、Chip、Segmented、Switch、Toast；对话里输入框上方的 WaitCard | `views/Session.tsx`、`SessionMessage.tsx`、`SessionComposer.tsx`、`SessionSteer.tsx`、`SessionModeration.tsx`、`NoticeStrip.tsx` 及样式；`views/Home.tsx`（→ 空的对话）、菜单栏「新建 Work」、`shell/BackButton.tsx`（→ ConvHeader 的返回）；信息栏 `rail.tsx`、花费、执行横条、轮次小地图 `turnmap.tsx`、自绘滚动条 `scrollthumb.tsx`；多栏并排（`App.tsx` `Sessions`、`panes.ts` 的 beside 部分）；`CouncilModal.tsx`（→ 对话里的卡片）；行内问答和权限的旧卡片（→ WaitCard）；`phone.css` 的对话段 | 新的对话页；新对话就是空的对话 |
| 3 团队的工作 | RoundDivider、RoundBar（含计划 / 合并开关）、TaskRow、PlanCard、EndCard；执行者的对话（同一个对话画面，多「中断任务 #x」） | 工作组页 `views/Work.tsx`、run 页 `views/Run.tsx`、「这一轮」侧栏 `views/RunSide.tsx`、轮次菜单、计划待批准 dock；接力链和交接卡 `relay.tsx`、`handoff.tsx`、原地 / 新目录标记 `runmode.tsx`、`deleteRun.tsx`、项目概览 `views/Workspace.tsx`；列表里的工作组行和执行会话行；`work.css`、`relay.css`、`views/workspace.css`；旧路由 `#/work/…`、`#/runs/…` 改为重定向到 Leader 的对话 | 不再有工作组页和轮次侧栏；计划、进度、做完了都在对话里 |
| 4 面板 | Panel（并排 / 盖上 / 整屏）、DiffView；四个标签：改动（顶部可切到「提交」）、文件、终端（后台进程是其中一个标签）、浏览器；扩展注册的标签 | 工具列 `ToolColumn.tsx`、`tabs.tsx`、`panes.ts`、`lib/docks.ts`；**底部 dock 和底部终端**；**全局 Git 页 `views/Git.tsx` 和 `#/git`**（→ 面板「改动 → 提交」）；提交图的独立入口（`commitgraph.tsx`、`gitgraph.tsx` 并入「提交」）；活动、事件流的标签（`ActivityFeed.tsx`，挪到开发者工具）；任务详情页 `#/runs/<id>/tasks/<t>`（→ 执行者的对话 + 面板「改动」按任务分组）；`files.css`、`git.css`、`browser.css`、`activityfeed.css`、`commitgraph.css` | 一个右侧面板，宽屏并排、较窄时盖在对话上、手机整屏 |
| 5 设置 | SettingsNav、SettingsPage、SettingRow、QuotaMeter；子页：通用（外观、语言、通知）、AI 服务、用量、连接与设备、网络、偏好与经验、扩展、关于 | `views/Settings.tsx`、`Services.tsx`、`services/*`、`Quota.tsx`、`Usage.tsx`、`Network.tsx`、`Connection.tsx`、`Devices.tsx`、`NodesView.tsx`、`Expertise.tsx`、`Lessons/*`、`ToolTabs.tsx`、`Agents.tsx`（`#/agents` → AI 服务）、`ui/SettingRow.*`；`usage.css`、`expertise.css`、`lessons/lessons.css`；菜单栏「显示信息栏」 | 设置、账号、用量收在一处；`#/usage`、`#/git` 等旧链接都有去处 |
| 6 收尾 | 配对页、版本不匹配页用新组件重写；Tooltip 接管悬停提示 | `TitleTip.tsx`；**`phone.css`、`mobile.css` 删除**（配对段随配对页迁入 `remote/` 的模块样式）；`styles.css` 余下部分、根目录其余 `*.css`；`views/`、`shell/` 清空；第 1–5 轮留下的重定向 | 旧 CSS 归零 |

顺序的理由：外壳和列表先行，否则新页面没有地方放，而且「等你」是手机上最常用的入口；对话是唯一主概念，第 2、3 轮集中做；面板依赖对话的顶栏按钮，放在对话之后；设置独立、风险小；收尾只剩没有画面变化的清理。

**过渡期的入口：** 第 1 轮去掉图标栏后，「用量」和「工具」下的页面（Git、偏好、经验、扩展、节点）暂时从列表底部的设置进入：第 1 轮在旧设置页顶部临时加一组链接，第 4、5 轮各自接管时删掉。这是唯一允许加到旧代码里的东西，PR 里标明。

**README §8 还没拍板的项：** 按 README 当前方案排进上表，用户若改，只影响对应的那一格：
- §8.1 执行者的对话不在列表里：第 1 轮列表的 view-model 过滤掉执行者对话；若用户要保留，改成在团队对话下面缩进一层显示，只改 view-model，不改组件。
- §8.2 回复用衬线字：只是 `--font-voice` 一个 token；若用户要无衬线，改 token，不改组件。
- §8.3 去掉多栏并排和底部终端：分别在第 2 轮、第 4 轮删除；若用户要保留，对应的那部分不删，改成在 AppShell 里多一个可选区域，作为新组件进 README §5，不沿用旧的 `panes.ts`。
- §8.4 去掉全局 Git 页：第 4 轮删除；若用户要保留，在设置里加一个「仓库」子页，复用面板「改动 → 提交」的组件。
- §8.5 计划 / 合并开关在 RoundBar 里：第 3 轮；若用户要全局默认值，第 5 轮在设置「通用」里加两行 SettingRow，RoundBar 里的开关仍保留。

### 4.2 新旧共存期

- **按页硬切**（推荐，见取舍 2）：一页的新版在同一个 PR 里接管它的路由并删掉旧版。没有长期开关，因而没有两套代码要同时维护；风险由合入前的截图和 dev 场景兜住。
- 第 1 轮之后，新外壳里会暂时装着旧页面（对话、面板、设置）。旧页面继续用旧全局 CSS（第 6 轮前 `styles.css` 还在），新组件用 CSS Modules，两边互不影响。外壳只给页面一块区域，不对页面内部写样式。
- 旧 token 名（`--ink`、`--fs-body` 等）在过渡期作为新 token 的别名保留在旧文件里，最后一个使用者删除时一起删。
- 路由：旧链接（`#/todos`、`#/work/…`、`#/runs/…`、`#/git`、`#/usage`、`#/agents`、各设置子页）在接管的那一轮改成重定向到新位置，第 6 轮统一删除重定向。

### 4.3 每页验收

- 每页至少一个 dev 场景（`dev/scenarios.ts` + `dev/MockBridge.ts` 的数据），场景和原型的画面一一对应，截图和 `docs/design/v5/shots/` 里同名的 `d-*`、`p-*` 并排比对。
- 截 **1440 × 900 和 390 × 844，亮暗两色**，共四张，随 PR 附上并发给用户。面板和列表这两轮另截 **1024 宽**（中档：面板盖在对话上），各亮暗一张。
- **手机宽度必须带触屏。** 布局档靠容器宽度，390 宽就会进入一次一屏；但 `--hit` 44 和长按菜单靠 `pointer: coarse`，`gui_screenshot` 工具目前没有触屏参数。第 0 轮二选一：给 hub 的 `gui_screenshot` 加一个 `mobile` 参数（对应 `scripts/screenshot.mjs` 已有的 `--mobile 1`）；或在补上之前，手机截图用 `npm run screenshot -- --mobile 1`。
- 每个新场景同时被 `scripts/browser-regression.mjs` 走一遍「390 宽无横向滚动」检查。

### 4.4 需要补的 dev 场景

和 `prototype.html` 的 `screen=` / `set=` 一一对应，场景名用 `v5-` 加原型的画面名，内容照原型那一屏的数据。现有 153 个场景里围绕 run 页、右侧栏、工作组页的，随第 3、4 轮删除。

| 场景 | 对应原型 | 内容 | 用在 |
|---|---|---|---|
| `v5-list` | `screen=list` | 列表顶部三张「等你」卡片：一个问题（选项 + 自己写）、一个确认（允许 / 不允许）、一个合并（合并到 main），每张写明所在对话；下面置顶、两个项目分组、不在项目里、折叠的已归档；行上有在做（蓝点）、等你（暖点）、失败（红点）、空闲（只有时间）各一；一个很长的标题 | 第 1 轮 |
| `v5-list-calm` | — | 没有等你的事：「等你」一块不显示（可由现 `empty` 改造出「第一次打开」） | 第 1 轮 |
| `v5-new` | `screen=new` | 新对话：「要做什么？」、输入框下的项目、模型、团队 chip；带一段草稿（可由 `kept-draft` 改造） | 第 2 轮 |
| `v5-chat` | `screen=chat` | 普通对话：多轮、收起的「过程」、改过的文件、代码块、长路径、图片；回复末尾「在做」的一行浅字；输入框上方「排队 1」 | 第 2 轮 |
| `v5-chat-keyboard` | — | 同上，手机上输入框获得焦点、可视高度变矮 | 第 2 轮 |
| `v5-plan` | `screen=plan` | 团队：对话里一张计划卡（等你批准，暖边，批准 / 改一下），任务行带执行者和模型；列表顶部同一件事的「等你」卡片 | 第 3 轮 |
| `v5-team` | `screen=team` | 团队在做：钉在顶部的「第 1 轮」进度（收起一行 / 展开任务列表加计划 / 合并开关），任务行状态排队 / 在做 / 检查 / 退回 / 完成 / 等你各有；输入框上方「等你」：一个问题、一个确认 | 第 3 轮 |
| `v5-worker` | — | 从任务行进入的执行者对话：顶栏可返回团队对话，⋯ 里有「中断任务 #x」 | 第 3 轮 |
| `v5-done` | `screen=done` | 「第 1 轮做完了」结尾卡：做完的任务（勾）、合并到 main、看改动；另一条已合并的轮收成「已合并到 main」 | 第 3 轮 |
| `v5-panel` | `screen=panel` | 团队对话打开面板「改动」：按任务分组的文件、一个文件的 DiffView；顶部切到「提交」；文件、终端（含一个后台进程标签）、浏览器各有内容；截 1440 / 1024 / 390 三档 | 第 4 轮 |
| `v5-settings` | `screen=settings` + `set=…` | 一个场景，路由切子页：通用、AI 服务（可用 / 要登录 / 没装各一）、用量（正常和快用完的额度条，设置项上的暖点）、连接与设备（本机、远程节点、配对设备）、网络、偏好与经验、扩展、关于；手机上先是设置导航，点一项进设置页 | 第 5 轮 |
| `v5-offline` | — | 断开时顶部的 Banner、有更新的 Banner（可由 `connection-offline` 改造） | 第 1 轮 |
| `v5-overflow` | — | 压力场景：超长标题、超长链接、宽表格、长模型名（可由 `work-phone`、`home-long-model` 改造） | 每轮回归 |

---

## 5. 评审清单（每个 v5 PR）

- [ ] 新 `.tsx` 在 `app/`、`features/`、`ui/` 下，组件名用 README §5 的；展示组件不 import 数据层，接口调用只在页面组合里。
- [ ] 「显示什么」的逻辑在 `model.ts`，有单测；状态词只用 README §3.4 的。
- [ ] 新 CSS 是 `.module.css`，只有 `var(--…)`；宽度条件只有 `@container app` 的 719 / 720（1180 只在 `frame.css`），没有视口宽度媒体查询。
- [ ] 没有在 `platform/` 以外判断端、宽度、输入方式或桥。
- [ ] 按 4.1 删掉了这一轮的旧组件、旧样式、旧场景断言和 README 标为「去掉」的入口；指标数字贴在描述里，且没有一项上升。
- [ ] 截图：1440 / 390（触屏）× 亮 / 暗，面板和列表另加 1024；和 `shots/` 同名图对照过。

---

## 6. 需要用户拍板的取舍

1. **样式隔离：CSS Modules（推荐） vs 全局类名 + 前缀约定。**
   CSS Modules：Vite 自带、仓库已有一个先例（`ui/SettingRow.module.css`），类名自动隔离，「一个组件改了别的组件」在写法上就做不到，删组件时样式一起删干净；代价是 dev 工具里看到的类名带哈希、旧的 `uxGuards` 式正则断言不能再用。全局类名加前缀：和现有代码一致、看着直观，但隔离全靠自觉，9100 行就是这么叠出来的。
2. **新旧共存：按页硬切（推荐） vs 设置里一个「新界面」开关并行一段时间。**
   硬切：只有一套代码，删除彻底，靠截图和场景把关；坏处是某页新版有问题时只能修，不能让用户临时切回。开关：可以回退，但开关期间两套页面都要维护，旧代码删除会被一拖再拖，和「删旧而不是覆盖」相反。
3. **旧页面是否在第 0 轮就接上新 token。**
   接上（推荐）：把旧 `:root` 里的颜色、字号变量改成指向新 token，所有页面一次换上新的颜色和字号档，全局统一感立刻有，也一次清掉 `styles.css` 变量定义里的 130 个硬编码颜色；坏处是还没重建的旧页面可能出现局部不协调（对比度、密度），持续到它被重建。不接：旧页面保持原样，界面在几轮里新旧两种风格并存。
