// 设置 → 团队笔记: three notes agents shared with `note_write scope=team`, written by two
// teammates at different times. No real addresses or keys.
import type { Note } from "@bindings/Note";
import { emptyState, type MockState } from "./MockBridge";
import { ago, team } from "./fixtures";

export function notesScene(empty = false): MockState {
  const { ada, rex, mia, sam } = team();
  const note = (key: string, author: string, minutes: number, text: string): Note => ({
    scope: "team", run_id: null, key, text, author, updated_at: ago(minutes),
  });
  const notes = [
    note(
      "constraints",
      ada.id,
      60 * 26,
      [
        "- 未经同意不要在这台机器上安装软件或工具链，缺工具就停下来问。",
        "- 报告、日志和测试里不写真实的代理地址、token 或凭据，用 `proxy.example.test` 这类占位。",
        "- 界面改动合入前必须看过截图：桌面和手机、亮暗两色。",
        "- 不跑全量集成测试，只跑和改动相关的：",
        "",
        "```sh",
        "cargo test -p hub notes -- --test-threads=2",
        "```",
      ].join("\n"),
    ),
    note(
      "ui-v5",
      rex.id,
      12,
      [
        "## 界面 v5 的规则",
        "",
        "文案短，说明放悬停提示；能用图标就不写字。",
        "",
        "1. 只有「对话」一个主概念，状态只用一个词。",
        "2. 取值只来自 `styles/tokens.css`，组件里只写 `var(--…)`。",
        "3. 断点只有 720 和 1180，都写成容器查询。",
        "",
        "> 桌面和手机共用一套组件，不另写手机覆盖样式。",
      ].join("\n"),
    ),
    note(
      "next-round-plan",
      mia.id,
      60 * 3,
      [
        "# 下一轮",
        "",
        "- [ ] 设置里加「团队笔记」页",
        "- [ ] 队员对话按任务分段",
        "- [ ] 用量页显示重置时间",
        "",
        "先做第一项，其余等这一轮合入后再排。",
      ].join("\n"),
    ),
  ];
  return { ...emptyState(), agents: [ada, rex, mia, sam], notes: empty ? [] : notes };
}
