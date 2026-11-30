# v5 工程架构：多端统一、分层解耦、样式收敛、迁移顺序

> 本文只定规则和接入方式。token、组件的具体名字以同目录的 `README.md` / `tokens.css` / `prototype.html`（design 任务）为准，这里提到组件时用通用名（按钮、行、底部面板……）。
> 数字由一次性脚本在 `crossagents/dcecb9c2-round-3dda3be8-arch` 分支上统计（2026-11-30），脚本不进仓库；第 3 节说明以后怎样每轮重新量。

---

## 0. 结论（一页）

**现状一句话：** 三端（桌面 Tauri、Android 包、PWA）已经是同一份前端代码，这是好底子；乱的是它上面三层——样式 9121 行叠加覆盖，页面组件自己取数据，平台判断散在各处。

| | 现状 | v5 目标 |
|---|---|---|
| 多端 | 一份代码三个构建目标，但「手机」靠 `phone.css`(577) + `mobile.css`(439) 最后加载去**覆盖**桌面规则 | 一套响应式布局，从小屏往大屏写，没有覆盖层；`phone.css`、`mobile.css` 归零 |
| 取值 | 颜色 352 处写死（hex 216 + rgb/hsl 136）、字号 540 处写死 px（21 种值）、间距 1454 处写死 px、断点 14 种 | `tokens.css` 是唯一取值来源，组件 CSS 只写 `var(--…)`；断点 1 个 |
| 作用域 | 3232 个全局选择器，65 个在多个文件里重复定义 | 组件样式和组件放在一起，CSS Modules 自动隔离；全局只剩 tokens、基础排版、外壳布局三份 |
| 分层 | 79 个页面/外壳组件里 50 个直接 import `api`/`hub`/`session`，`.tsx` 里 161 处直接 `api.xxx(` | 数据层 → 纯函数 view-model（单测）→ 只吃 props 的展示组件 → 页面组合；只有页面组合这一层碰数据 |
| 平台 | `.tsx` 里 50 处直接判断平台（`matchMedia`/`useIsNarrow`/`useIsTouch`/`__TARGET__`/`getBridge()`/`remoteClient`） | 全部经过一个 `platform/` 适配层；组件只问「能力」，不问「我是哪个端」 |

**五条规则（以后评审照这五条看）：**
1. **一个取值来源。** 颜色、字号、间距、圆角、阴影、动效只在 `tokens.css` 里有数字；别处出现数字就是缺 token，去补 token，不就地写。
2. **一套布局。** 默认就是手机宽度的写法，宽屏用一个断点（`min-width: 760px`）往上加；组件内部按自身宽度用容器查询。不写「手机覆盖」。
3. **数据只在页面组合层取。** 展示组件不 import 数据层，只拿 props 和回调；「显示什么」由纯函数 view-model 算出并有单测。
4. **平台差异只经过 `platform/`。** 组件问 `canOpenTerminal`、`input: touch` 这样的能力，不问 `android`。
5. **重建即删除。** 每页重建的同一个 PR 里删掉它的旧组件和旧样式；用第 3 节的指标做「只降不升」的守卫测试。

**迁移：** 先做一轮看不出变化的地基（第 0 轮），之后每轮重建 2–3 页，每轮能单独发版；按页硬切，不做长期并行开关；每页验收是 dev 场景 × {1440, 390} × {亮, 暗} 四张截图。共 6 轮，第 6 轮结束时旧 CSS 归零。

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
平台适配       platform/：端、输入方式、尺寸、桥能力、视口与键盘
```

依赖方向只能向下，越层是评审时直接打回的问题：

- **数据层**：保留现有文件和位置（搬家只会制造 import 改动，不带来解耦）。允许小的增补（例如给某个 view-model 需要的资源加一个共享 hook），不改 hub 接口。
- **view-model**：纯 TypeScript，不 import React、不 import 数据层的运行时（只 import `@bindings` 类型），不读时间和环境——`now`、视角（`lib/perspective.ts`）等作为参数传入。输出是**已经能直接显示的东西**：按名词规则写好的中文文案、格式化好的时间、`tone`（如 在做 / 等你 / 完成 / 失败）这样的语义状态，**不输出 CSS 类名或颜色**。
  - 「界面只有对话一个主概念」是 view-model 的职责：hub 里仍有工作组、轮、任务、问题，对话页的 view-model 把对话记录、这段对话关联的工作（计划、进度、等你确认的事、结尾块）折成**一条时间线**，展示组件只画时间线上的条目。这样 hub 不动，界面也不再长出「工作组页」「轮次侧栏」。
  - `lib/` 里已有的纯函数直接被 view-model 调用；某个函数只服务于一个区域时，随该区域重建一起挪进 `features/<区域>/`。
- **展示组件**：只吃 props；动作是回调（`onSend`、`onApprove`），不知道背后是哪个接口。可以有纯界面状态（展开/收起、悬停、输入框草稿），不能有数据状态（加载、重试、缓存）。
- **页面组合**：每个路由一个，薄：取数据（`useSharedAgents`、`useSession` …）→ 调 view-model → 渲染展示组件 → 把回调接到 `api`。加载中、出错用统一的通用组件表达。一个页面组合超过约 200 行，说明 view-model 或展示组件该拆了。
- **平台适配**：见 2.3。

### 2.2 目录结构

```
apps/gui/src/
  styles/
    tokens.css        唯一取值来源（design 任务产出，亮暗两套）
    base.css          元素级排版与重置：body、标题、正文、代码、链接、滚动条；只用 token
    frame.css         应用外壳的栅格：列表栏 / 对话 / 工具栏 / 底部 tab 的摆放；唯一写断点的文件
  platform/
    index.ts          usePlatform()：端、输入方式、尺寸档、能力
    viewport.ts       可视高度与键盘（由 lib/phoneViewport.ts 迁入）
    breakpoints.ts    断点常量（与 frame.css 的数字由守卫测试比对）
  ui/                 通用展示组件：按钮、图标按钮、行、分组、底部面板/浮层、头像、状态点、标签、
                      输入框、分段控件、进度刻度、空状态、加载与出错……每个 Foo.tsx + Foo.module.css
  features/
    conversation/     对话：model.ts + model.test.ts、时间线条目组件、输入框、ConversationPage.tsx
    conversation-list/
    new-conversation/
    settings/         设置、账号、用量、AI 服务、网络、连接、设备收在一处
    tools/            文件、Git、终端、浏览器
  app/
    App.tsx · routes.ts   外壳与路由（由现 App.tsx、router.ts 收敛而来）
  api.ts hub.ts session.ts …   数据层，位置不变
  lib/                纯函数工具（保留；区域专用的随重建挪走）
  dev/                mock 与场景（保留）
```

旧的 `views/`、`shell/`、根目录下的页面组件和 `*.css` 不移动，只在被重建时删除。目录本身就是进度条：第 6 轮结束时 `views/`、`shell/` 和根目录的 `*.css` 应该是空的。

### 2.3 平台适配层

`platform/` 对外只给一个钩子 `usePlatform()` 和少量非 React 的同名函数，返回：

- **尺寸档** `size: "compact" | "regular"`：只用于**结构**不同的地方（手机上列表和对话是前后两屏、底部 tab；宽屏三栏）。只有外壳（`app/`）和极少数页面组合可以用；展示组件不用，展示上的差异交给 CSS。
- **输入方式** `input: "pointer" | "touch"`：用于**行为**不同的地方（悬停按钮 ↔ 长按菜单）。
- **能力** `can.terminal`、`can.browser`、`can.connection`、`can.updates`、`can.pairing`……：由桥上可选成员推出来。**组件问能力，不问端。** 「Android 上没有终端」写成 `!can.terminal`，以后 PWA 有了终端不用改组件。
- **端** `target`：只给 `platform/` 内部和 `main.tsx` 用，业务代码不读。

规则：`matchMedia(`、`__TARGET__`、`getBridge()`、`remoteClient`、`isCoarsePointer`、`useIsNarrow` 只能出现在 `platform/`、`main.tsx`、数据层和 `remote/` 里；守卫测试统计其余地方的出现次数（第 3 节）。桥接本身（`tauriBridge.ts`、`remote/*`、`bridge.d.ts`）位置和接口不变。

### 2.4 一套响应式布局

- **从手机往上写。** 组件的默认样式就是 390 宽、触屏下应有的样子（v4 §6.0.0 那六条手机规则直接成为默认规则：可视区高度、正文上不浮东西、永不横向滚动、次要信息一行、44px 触控、16px 边距）；宽屏的差异用 `@media (min-width: 760px)` 往上加。不再存在「后加载的文件把桌面规则改回手机」。
- **一个视口断点，只写在 `styles/frame.css`。** 外壳的栅格由它切换；`platform/breakpoints.ts` 里同一个数字给 `size` 用，守卫测试比对两边一致（CSS 自定义属性不能用在媒体查询里，所以只能两处写、用测试绑住）。
- **组件内按自己的宽度变化用容器查询**（`@container`）。同一个组件放在宽屏的侧栏里和手机全屏里自然不同，不需要知道视口多宽。三端的 WebView（WebView2、macOS 13+ 的 WKWebView、Android System WebView）都支持。
- **输入方式的纯视觉差异**用 `@media (hover: hover)` / `(pointer: coarse)` 写在组件自己的样式里；行为差异走 `usePlatform().input`。
- 键盘与安全区：`platform/viewport.ts` 写 `--app-height` 和键盘状态，`frame.css` 用 `env(safe-area-inset-*)`；Android 原生层的处理（`patch-android-manifest.mjs`）不变。

### 2.5 样式：放哪、作用域、取值

- **全局只有三份：** `tokens.css`、`base.css`、`frame.css`，在 `main.tsx` 按这个顺序加载。它们之间没有覆盖关系，只有「取值 → 元素 → 栅格」的分工。
- **组件样式和组件放在一起：** `Foo.tsx` 旁边的 `Foo.module.css`，由 CSS Modules 自动加作用域。一个组件不改别的组件的内部样式；要变体就给 props（`tone`、`size`），在自己的样式里写变体。
- **只用 token：** 组件 CSS 里颜色、字号、行高、间距、圆角、阴影、时长只能是 `var(--…)`。允许的字面量：`0`、`1px` 的线宽、`100%`/`auto`/`fr` 这类布局值、`44px` 触控下限若 tokens 里没有。缺值时去 `tokens.css` 加，不就地写。主题只换 token，组件里不写 `[data-theme=dark]`。
- **不写 `!important`，不写 ID 选择器，不选别的组件的类名，选择器嵌套不超过两层。**
- **`.tsx` 不写颜色和间距**：`style={{…}}` 只用于真正动态的值（拖动宽度、进度百分比、头像色从 token 里选）。

### 2.6 命名

| 东西 | 规则 | 例 |
|---|---|---|
| 区域目录 | kebab-case，用界面上的名词，不用 hub 内部名词 | `conversation`、`settings`（不叫 `run`、`work`、`session`） |
| 页面组合 | `<Name>Page.tsx`，每个路由一个 | `ConversationPage.tsx` |
| view-model | `model.ts`，导出 `toXxxView(input): XxxView` | `toConversationView` |
| 展示组件 | PascalCase，文件名 = 组件名；props 类型 `<Name>Props` | `PlanCard.tsx` |
| 样式 | 同名 `.module.css`，类名 camelCase | `PlanCard.module.css` → `.taskRow` |
| 平台能力 | `can.<名词>`，不写端名 | `can.terminal` |
| 文案 | 写在 view-model 或展示组件里，遵守名词规则（v5 README） | 「等你」「在做」 |

### 2.7 组件之间怎么复用

- 被两个及以上区域用到的展示组件进 `ui/`；只一个区域用的留在区域里，第二次被需要时再上提，不预先抽象。
- `ui/` 组件不 import `features/`；`features/a` 不 import `features/b` 的内部组件，要共用就上提到 `ui/`。
- 组合靠 children 和插槽 props（行的「左边、标题、副行、右边」），不靠一个组件塞十几个布尔开关。
- 自适应容器（宽屏浮层 ↔ 手机底部面板）只有一个通用组件，由 `platform` 的尺寸档决定形态；现 `shell/AdaptiveSheet.tsx` 是它的前身。
- 组件清单以 design 任务的 README 为准；新加通用组件时，先在 `prototype.html` 或 dev 场景里出现过。

---

## 3. 怎样删旧而不是覆盖

### 3.1 规则

1. **重建一页 = 在同一个 PR 里删掉这一页的旧组件、旧样式、旧场景断言。** 删 CSS 前对每个类名在 `apps/gui/src` 里 grep，只剩旧文件和要删的组件引用才删；还有别处用的，留给用它的那一页删。
2. **不允许新增任何覆盖旧样式的规则。** 新组件用 CSS Modules，天然不碰旧的全局类名；旧页面如果在新外壳里显示不对，改旧页面自己的样式或尽快重建它，不在新文件里写补丁。
3. **`phone.css`、`mobile.css` 只减不增。** 从第 0 轮起禁止往里加规则。
4. `lib/uxGuards.test.ts` 里绑在旧 CSS 上的断言，随对应页面删除；新页面的「不许回退」写成对 view-model 的单测或对新组件的守卫，不再用正则匹配 CSS 文本。
5. 旧路由在新页面接管后改成重定向（如工作组页的旧链接 → 对应的对话），重定向留一个发版周期后删除。

### 3.2 指标（自动检查，只降不升）

第 0 轮加一个统计脚本（`apps/gui/scripts/ui-metrics.mjs`，只用 Node 自带模块）和一个守卫测试：脚本输出下表的数字，测试把数字和仓库里记录的上限（`docs/design/v5/metrics.json`）比较，**超过上限就失败；降了就要求同一个 PR 把上限改成新值**（棘轮）。每轮的 PR 描述贴「上一轮 → 这一轮」的数字。

| 指标 | 怎么量 | 现在 | 目标 |
|---|---|---:|---:|
| 旧 CSS 行数 | 除 `styles/*.css`、`*.module.css`、`fonts.css`、`dev/` 外所有 `.css` 的行数 | 8978 | 0 |
| 覆盖层行数 | `phone.css` + `mobile.css` | 1016 | 0 |
| 写死颜色 | `tokens.css` 以外 CSS 里的 `#hex`、`rgb()`、`hsl()`、`oklch()`、`color-mix()` 出现次数，加 `.tsx` 里的颜色字面量 | 352 + 11 | 0 |
| 写死字号 | `tokens.css` 以外 `font-size: Npx` 次数 | 540 | 0 |
| 写死间距 | `tokens.css` 以外 `padding/margin/gap` 里带 px 的声明数 | 1454 | 0（1px 线宽除外） |
| 断点 | `frame.css` 以外的 `@media (max/min-width…)` 次数；不同断点值的个数 | 47；14 种 | 0；1 种 |
| 重复选择器 | 在两个及以上 CSS 文件里定义的选择器个数 | 65 | 0 |
| 组件直接取数据 | `features/`、`ui/` 里 import 数据层的展示组件个数（`*Page.tsx` 除外）；旧目录里 import 数据层的 `.tsx` 个数 | —；50 | 0；0 |
| 组件直接调接口 | `*Page.tsx` 以外 `.tsx` 里 `api.xxx(` 次数 | 161 | 0 |
| 散落的平台判断 | `platform/`、`main.tsx`、`remote/`、数据层以外的 `matchMedia(`、`__TARGET__`、`getBridge()`、`remoteClient`、`useIsNarrow(`、`useIsTouch(`、`isCoarsePointer(` 次数 | 50 | 0 |
| 内联样式 | `.tsx` 里 `style={{` 次数 | 94 | 只留动态值（目标 ≤ 20） |

新目录（`features/`、`ui/`、`styles/`、`platform/`）从第一天起就是 0，守卫测试对它们**直接断言为 0**；旧目录的数字用棘轮慢慢降。

### 3.3 每轮怎么量

1. 跑统计脚本，数字写进 PR 描述，和上一轮对比。
2. `npm test` 跑守卫（第 0 轮把 `package.json` 的测试 glob 扩到 `src/features/**`、`src/platform/*`、`src/ui/*`）。
3. 截图验收（4.3）。三样都齐，lead 才看合入。

---

## 4. 迁移顺序

### 4.1 每轮的内容

每轮都能单独发版；每轮结束时界面上没有半新半旧的同一页。

| 轮 | 重建 | 同时删除 | 发版后用户看到 |
|---|---|---|---|
| 0 地基 | `styles/tokens.css` 接入（design 产出）、`base.css`、`frame.css` 骨架；`platform/`（包住 `lib/layout.ts`、`useInputMode`、`phoneViewport`、`media`）；`ui/` 最小一组（按钮、行、底部面板、状态点）；指标脚本 + 守卫 + 测试 glob；截图脚本（4.3） | `MobileChrome` 一类已无人引用的残留；旧 `:root` 的硬编码值改成指向新 token（见取舍 3） | 几乎没有变化（若取舍 3 选「接上」，颜色和字号统一一次） |
| 1 | 应用外壳（列表栏 / 对话 / 工具栏 / 手机底部 tab）+ 对话列表 | `shell/shell.css` 的外壳与列表部分、`shell/ConversationListPane.tsx`、`mobile.css`/`phone.css` 里对应段落、`App.tsx` 里的窄屏分支 | 新的外壳和列表；手机上列表是第一屏 |
| 2 | 对话（单人）：顶栏、消息、过程折叠、输入框 | `views/Session.tsx`、`SessionMessage.tsx`、`SessionComposer.tsx` 及其样式（`sessionmessage.css`、`session-polish.css`、`steer.css`…）、`phone.css` 的对话段 | 新的对话页 |
| 3 | 团队的工作进对话：计划卡、进度、等你确认的事、结尾块（合并、看改动） | `views/Run.tsx`、`RunSide.tsx`、`Work.tsx`、`work.css`、`relay.css`、工作组页路由（改重定向）、轮次侧栏 | 不再有工作组页和轮次侧栏 |
| 4 | 设置一处：设置首页、账号、用量、AI 服务、网络、连接、设备 | `views/Settings.tsx`、`Quota.tsx`、`Usage.tsx`、`Services.tsx`、`Network.tsx`、`Connection.tsx`、`Devices.tsx`、`usage.css` 及 `styles.css` 对应段 | 设置、账号、用量收在一处 |
| 5 | 新对话 + 待办（若 README 保留独立入口）+ 配对页 | `views/Home.tsx`、`TodosView.tsx`、`mobile.css` 配对段（迁入 `remote/` 的模块样式）；**`phone.css`、`mobile.css` 删除** | 覆盖层归零 |
| 6 | 工具：文件、Git、终端、浏览器；其余零散页（经验、扩展、节点） | `styles.css` 余下部分、根目录其余 `*.css`、`views/`、`shell/` 清空 | 旧 CSS 归零 |

顺序的理由：外壳先行，否则新页面没有地方放；对话是最常用的、也是 v5 的唯一主概念，第 2、3 轮集中做；设置独立、风险小；工具区复杂但不常看，最后。

### 4.2 新旧共存期

- **按页硬切**（推荐，见取舍 2）：一页的新版在同一个 PR 里接管它的路由并删掉旧版。没有长期开关，因而没有两套代码要同时维护；风险由合入前的四张截图和 dev 场景兜住。
- 第 1 轮之后，新外壳里会暂时装着旧页面。旧页面继续用旧全局 CSS（第 6 轮前 `styles.css` 还在），新组件用 CSS Modules，两边互不影响。外壳给页面的只是一块区域，不对页面内部写样式。
- 旧 token 名（`--ink`、`--fs-body` 等）在过渡期作为新 token 的别名保留在旧文件里，最后一个使用者删除时一起删。
- 路由：旧链接（工作组、run、各设置子页）在接管的那一轮改成重定向到新位置，下一轮删除重定向。

### 4.3 每页验收

- 每页至少一个 dev 场景（`dev/scenarios.ts` + `dev/MockBridge.ts` 的数据）；截 **1440 × 900 和 390 × 844，亮暗两色**，共四张，随 PR 附上并发给用户。
- **手机宽度必须是触屏模拟。** `gui_screenshot` 工具目前没有触屏参数，390 宽截出来是「窄的桌面」（悬停按钮还在、长按菜单没有）。两个办法，第 0 轮选一个：给 hub 的 `gui_screenshot` 加一个 `mobile` 参数（对应 `scripts/screenshot.mjs` 已有的 `--mobile 1`）；或在补上之前，手机截图用 `npm run screenshot -- --mobile 1`。
- 每个新场景同时可以被 `scripts/browser-regression.mjs` 走一遍「390 宽无横向滚动」检查（v4 已在 24 个场景上这样扫过）。

### 4.4 需要补的 dev 场景

现有 153 个场景大多围绕 run 页和右侧栏，v5 之后一部分会作废（随第 3 轮删除）。需要新增或改造的（名字是建议）：

| 场景 | 内容 | 用在 |
|---|---|---|
| `v5-list` | 对话列表：置顶、两个项目分组、一段在等你、一段在做、一段很长的标题、一段归档 | 第 1 轮 |
| `v5-list-empty` | 第一次打开（可由现 `empty` 改造） | 第 1 轮 |
| `v5-chat` | 单人对话：多轮、过程折叠、代码块、长路径、图片 | 第 2 轮 |
| `v5-chat-keyboard` | 同上，手机上输入框获得焦点、可视高度变矮 | 第 2 轮 |
| `v5-chat-streaming` | 回复正在流出、排队一条消息（可由 `live-stream`、`delivery` 改造） | 第 2 轮 |
| `v5-team-plan` | 对话里出现待批准的计划卡 | 第 3 轮 |
| `v5-team-running` | 对话里显示进度（6 个任务做完 2 个） | 第 3 轮 |
| `v5-team-needs-you` | 等你确认：一个问题、一个审批、Leader 停下了 | 第 3 轮 |
| `v5-team-done` | 结尾块：做完了、合并到 main、看改动；以及有冲突 | 第 3 轮 |
| `v5-settings` | 设置首页，每行都有当前值 | 第 4 轮 |
| `v5-accounts-usage` | 多家服务的账号与剩余额度（含额度用完、风控暂停，可由 `usage`、`accounts-risk` 改造） | 第 4 轮 |
| `v5-connection` | 本机 / 远程 / 离线 三种连接状态（可由 `connection-*` 改造） | 第 4 轮 |
| `v5-new` | 新对话：选目录、选模型、带草稿（可由 `kept-draft` 改造） | 第 5 轮 |
| `v5-pairing` | 手机配对页 | 第 5 轮 |
| `v5-overflow` | 专门的压力场景：超长标题、超长链接、宽表格、长模型名（可由 `work-phone`、`home-long-model` 改造） | 每轮回归 |

---

## 5. 评审清单（每个 v5 PR）

- [ ] 新 `.tsx` 在 `features/`、`ui/` 下；展示组件不 import 数据层，接口调用只在 `*Page.tsx`。
- [ ] 「显示什么」的逻辑在 `model.ts`，有单测。
- [ ] 新 CSS 是 `.module.css`，只有 `var(--…)`，没有视口断点（断点只在 `frame.css`）。
- [ ] 没有在 `platform/` 以外判断端、视口或桥。
- [ ] 删掉了这一页的旧组件、旧样式、旧场景断言；指标数字贴在描述里，且没有一项上升。
- [ ] 四张截图（1440 / 390 触屏 × 亮 / 暗）。

---

## 6. 需要用户拍板的取舍

1. **样式隔离：CSS Modules（推荐） vs 全局类名 + 前缀约定。**
   CSS Modules：Vite 自带、仓库已有一个先例（`ui/SettingRow.module.css`），类名自动隔离，「一个组件改了别的组件」在写法上就做不到，删组件时样式一起删干净；代价是 dev 工具里看到的类名带哈希、旧的 `uxGuards` 式正则断言不能再用。全局类名加前缀：和现有代码一致、看着直观，但隔离全靠自觉，9100 行就是这么叠出来的。
2. **新旧共存：按页硬切（推荐） vs 设置里一个「新界面」开关并行一段时间。**
   硬切：只有一套代码，删除彻底，靠截图和场景把关；坏处是某页新版有问题时只能修，不能让用户临时切回。开关：可以回退，但开关期间两套页面都要维护，旧代码删除会被一拖再拖，和「删旧而不是覆盖」相反。
3. **旧页面是否在第 0 轮就接上新 token。**
   接上（推荐）：把旧 `:root` 里的颜色、字号变量改成指向新 token，所有页面一次换上新的颜色和字号档，全局统一感立刻有，也一次清掉 `styles.css` 变量定义里的 130 个硬编码颜色；坏处是还没重建的旧页面可能出现局部不协调（对比度、密度），持续到它被重建。不接：旧页面保持原样，界面在几轮里新旧两种风格并存。
