# 给在这个仓库里工作的 agent

## 提交署名

提交属于仓库的主人，不留 AI 的痕迹：

- 用仓库自己的 git 身份提交（`git config user.name` / `user.email`），不要用 `CrossAgents <crossagents@localhost>` 或任何工具的名字。
- 提交消息和 PR 描述里不加 `Co-authored-by: Claude …`、`Generated with Claude Code` 这类署名行。
- `.githooks/commit-msg` 会删掉这类行，并拒绝工具身份的提交；hub 自己的提交也用仓库的身份（`crates/orchestrator/src/workspace.rs` 的 `author_args`、`without_ai_attribution`）。
