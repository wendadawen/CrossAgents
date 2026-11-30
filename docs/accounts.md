# 账号：CrossAgents 接管（2026-11-30）

cc switch、用户自己的 CLI 目录和 shell 环境变量，都不能影响任何 agent。

## 两类厂商

| | 厂商 | 账号 |
|---|---|---|
| 多账号 | Claude、Codex、Qoder | 每个账号一个 CrossAgents 自己的目录 `<data>/accounts/<id>/`；不使用 `~/.claude`、`~/.codex`、Qoder 默认目录 |
| 只有本机登录 | Antigravity、Cursor、CodeBuddy | 恰好一个账号，就是本机登录（标签「本机登录」）；加第二个会被拒：`<vendor> 只能用本机登录，不支持多账号` |

`GET /v1/plugins` 每行的 `multi_account` 说明这一点（没有账号的插件也是 `false`）。GUI 在它为 `false` 时隐藏「添加账号」。

## 启动时

`Accounts::migrate_stored`：

- 只有本机登录的厂商：多出来的账号记录被忘掉（目录不删），绑在上面的 agent 改用本机登录。
- Claude/Codex/Qoder：home 就是 CLI 自己目录的账号，搬到新的 `<data>/accounts/<id>/`，id 和标签不变，读作未登录。绑在它上面（或没绑账号、隐式用默认目录）的 agent 的会话文件会复制过去，否则 `--resume <id>` 找不到上下文：
  - Claude / Qoder：`projects/<cwd-slug>/<session_id>.jsonl` 和同名目录；
  - Codex：`sessions/**/rollout-*<thread_id>*.jsonl`。
  - 只复制 hub 知道的会话（store 里的最后一个原生 id），不复制整个目录，不读凭据；旧目录只读，不写不删。

`Accounts::detect_defaults` 只登记三家「本机登录」厂商；不再把 `~/.codex`、`~/.claude` 登记成账号。

## 没有账号的 agent

Claude/Codex/Qoder 的 agent 没指定账号时，用该厂商「首选」账号（已登录的优先）；一个都没有就拒绝启动：`先在 设置 → 账号 里登录一个 <vendor> 账号`。

## 环境变量

启动任何为账号服务的 CLI 进程前，先移除继承来的路由/凭据/配置目录变量（`ANTHROPIC_*`、`CLAUDE_CONFIG_DIR`、`CLAUDE_CODE_USE_BEDROCK/VERTEX/FOUNDRY/OAUTH_TOKEN`、`OPENAI_*`、`CODEX_HOME`、`QODER_*`……见 `crossagents_core::is_inherited_account_env_key`），再设账号自己的。覆盖：会话（`launch`）、登录、状态/额度/模型探针、自检；终端续接命令先 `env -u …`（PowerShell 是 `Remove-Item Env:…`）再设账号的变量。代理变量不在其中。三家本机登录厂商靠的变量（`CODEBUDDY_*`、`CURSOR_*`、`HOME`、`XDG_*`）不动。

## 中转 / API 账号（Claude、Codex）

`Account.api = { base_url, key_hint, models }`。密钥只存在 hub 机器上账号目录里的 `.crossagents-api-key`（0600），不出现在 API、事件、日志、bindings 里。

- Claude：环境里 `ANTHROPIC_BASE_URL` + `ANTHROPIC_AUTH_TOKEN`，`CLAUDE_CONFIG_DIR` 仍是账号目录。
- Codex：驱动把 `CROSSAGENTS_RELAY_BASE_URL` 变成自定义 model provider（`-c model_providers.crossagents_relay.*`），密钥走环境变量 `CROSSAGENTS_RELAY_KEY`（`env_key`），不进 argv。
- 状态：「已登录」＝已设置密钥；没有套餐和额度，`note` 里这么说。
- `models` 非空时，就是这个账号上的 agent 能选的模型。
- 远程节点上的会话拿到同样的中转环境（端点和密钥）。
