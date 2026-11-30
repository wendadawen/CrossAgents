# CrossAgents 项目约定
给在这个仓库里干活的所有 agent。

## 沟通
- 和用户用中文。做了什么、没做什么、失败或跳过了什么，照实说。

## 机器和安全
- 未经用户明确同意，不在这台机器上安装软件或工具链，不改 home 目录和系统目录下的配置（包括 /Applications 里的程序）。缺工具就停下来问。
- 报告、日志、测试里不写真实的代理地址、token、Key 或凭据。
- 提交的作者是用户本人，不加 Co-Authored-By、Generated with 之类的 AI 署名。

## 编译和测试
- 不跑 mock-agent 全量集成测试，不跑 `cargo test --workspace`。这些测试会在临时目录反复造假 CLI 再执行，macOS 对每个新程序做恶意软件扫描，曾把机器卡到强制关机。
- 只跑和改动直接相关的测试：单元测试 `cargo test -p <包> --lib <名字>`，集成测试 `cargo test -p <包> --test <文件名>`，加 `-- --test-threads=2`。
- 编译可以用满多核。改代码过程中 `cargo check -p <改到的包>`，交付前 `cargo check --workspace --tests` 一次。
- 界面：`cd apps/gui && npx tsc --noEmit && npm test`（含界面指标棘轮）。

## 不兼容过去版本
- 代码里不留任何兼容 CrossAgents 过去版本的东西：不写读旧字段/旧格式的代码、升级迁移、旧链接或旧本机设置的兜底；界面、hub、节点、CLI 新老版本不互相兼容，版本不一致就提示升级。
- 数据格式有不兼容的变化时，把 hub 的 data-format 常量加 1：新版本启动发现老数据就挪到备份目录、从空白开始。
- 外部厂商 CLI 不同版本的输出差异不算，照常处理。

## 界面
- 口味：参照 Claude 桌面版、Cursor 的 agent 页。说明文字放悬停提示，文案短，能用图标就不写字，能调的尺寸都能拖。推理强度和速度档用模型自己的英文名（Low / High / Extra High / Max、Fast / Ultrafast），其他文案中文。
- 概念：界面只有「对话」一个主概念，团队、第 N 轮、任务都是对话里的内容。不对用户说 run / Work / 会话。用户自己没有名字和头像。
- 取值：`apps/gui/src/styles/tokens.css` 是唯一来源，组件 CSS 只写 `var(--…)`。字号 12/13/14/16/20，字重 400/500/600，间距 4/8/12/16/24/32/48，圆角 6/10/16/全圆。暗色只在 tokens 里写，组件里不写 `[data-theme]`。
- 断点只有 720 和 1180，都是 `@container app` 容器查询；桌面和手机共用一套组件和样式，不写手机覆盖样式。
- 分层：数据层（api.ts / hub.ts / session.ts）→ 页面组合 `features/<区域>/<Name>Page.tsx`（只有这层取数据）→ 纯函数 view-model（有单测）→ 只吃 props 的展示组件。新组件样式用 `.module.css`。
- 指标棘轮：`apps/gui/scripts/ui-metrics.json` 记上限，只降不升，降了就在同一改动里改成新值。
- 验收：合入前看截图（1440×900 和 390×844 触屏，亮暗两色），只跑 tsc/单测不算。截图存系统临时目录，报告写绝对路径。
- 原型和演示页写成仓库里的 HTML 文件，不发布到 claude.ai。

## Leader 的做法
- 写代码派给 Cursor 的 Grok 4.7 Extra High Fast（`grok-4.7-xhigh-fast`）；规划、设计、评审用 Opus；不用 Haiku。
- 小修小改自己改；大块活按层拆两三个任务，scope.allow 写到具体路径，免得互相排队。
- 派活用 CrossAgents 的任务或队员，让用户看得见；不用 CLI 内置的隐形子代理。
- 用户说 push 指推到 main：合入后 hook 会补一个「chore: 发布」版本提交，确认后 `git push origin main`（会触发发版）。
