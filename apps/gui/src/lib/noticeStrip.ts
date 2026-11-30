// System notices (a `kind: "notice"` message: the hub's digest of things an agent asked to hear
// about) as a person reads them: one short Chinese line each, the hub's English kept as the
// original behind a click. They never wait in 排队: while they wait they are one line over the
// input (views/NoticeStrip.tsx), once read they fold into a small card in the conversation.
//
// The digest's shape is the hub's (`compose_notices`, crates/hub/src/runtime.rs):
//
//   CrossAgents notices (things you asked to hear about):
//   To handle:
//   - [decide] Reminder (r1): …
//   Since last time:
//   - [silent] …
//
// Pure, tested in noticeStrip.test.ts.

import type { NoticeClass } from "@bindings/NoticeClass";

export type NoticeItem = {
  /** The hub's class; `undefined` for a notice that came as a plain message. */
  cls?: NoticeClass;
  /** The hub's words, as they came. */
  line: string;
  /** One short Chinese sentence for it. */
  summary: string;
};

const HEADER = "CrossAgents notices";
const CLASSES: readonly NoticeClass[] = ["silent", "batch", "unblock", "decide", "run_done"];
const MAX = 40;

/** The notices one message carries, in the hub's order. A plain-text notice is one item. */
export function parseNotices(input: string): NoticeItem[] {
  const text = input.trim();
  if (!text) return [];
  if (!text.startsWith(HEADER)) return [{ line: text, summary: summarize(text) }];
  const items: NoticeItem[] = [];
  for (const raw of text.split("\n").slice(1)) {
    const row = raw.trim();
    const m = /^- \[([a-z_]+)\] (.*)$/.exec(row);
    if (m) {
      const cls = (CLASSES as readonly string[]).includes(m[1]) ? (m[1] as NoticeClass) : undefined;
      items.push({ cls, line: m[2], summary: summarize(m[2], cls) });
    } else if (row && row !== "To handle:" && row !== "Since last time:" && items.length) {
      // A line that wrapped: it belongs to the item above.
      const last = items[items.length - 1];
      last.line = `${last.line}\n${row}`;
    }
  }
  return items;
}

/** Whether a notice asks for a decision (the hub's `decide`): the strip stands out for these. */
export const needsHandling = (item: NoticeItem) => item.cls === "decide";

/** The strip's one line: 「系统通知 3 条 · 1 条要处理」, and whether it should stand out. */
export function stripLine(items: readonly NoticeItem[]): { text: string; hot: boolean } {
  const handle = items.filter(needsHandling).length;
  return { text: `系统通知 ${items.length} 条${handle ? ` · ${handle} 条要处理` : ""}`, hot: handle > 0 };
}

/** The folded card's title in the conversation. */
export const cardTitle = (items: readonly NoticeItem[]) => `系统通知 · ${items.length} 条`;

const CJK = /[一-鿿]/;

/** One Chinese sentence for a notice line: a known shape in its own words, else by its class. */
export function summarize(line: string, cls?: NoticeClass): string {
  const first = line.split("\n")[0].trim();
  const key = /#([A-Za-z0-9_-]+)/.exec(first)?.[1];
  const task = key ? `#${key} ` : "";
  let m: RegExpExecArray | null;
  if ((m = /^Reminder \([^)]*\): (.*)$/.exec(first))) {
    const note = m[1].replace(/ — the wait was cut to .*$/, "");
    return cut(/the wait was cut/.test(m[1]) ? `等的事没发生，提醒到期：${note}` : `提醒：${note}`);
  }
  if ((m = /^Run continuation (\d+)\/(\d+)/.exec(first))) return `自动推进第 ${m[1]}/${m[2]} 次`;
  if ((m = /used (\d+)% of its (\w+) budget/.exec(first))) return `预算已用 ${m[1]}%`;
  if (/is reported done, but nothing verified it/.test(first)) return `${task}报告做完了，但没有检查通过`;
  if (/^The person interrupted/.test(first)) return `${task}被你中断，现在没人在做`;
  if ((m = /has gone back to .* (\d+) times/.exec(first))) return `${task}已退回 ${m[1]} 次，不再自动处理`;
  if (/was accepted, but the next step/.test(first)) return `${task}已通过，但下一步开不了`;
  if (/hit its quota/.test(first)) return `${task}额度用完，没有可换的账号`;
  if (/^Not landed:/.test(first)) return "没合并：和主分支有冲突";
  if (/^No answer to your question/.test(first)) return "问题没人及时回答，按默认继续";
  if (/^Watch\b/i.test(first)) return "关注的事有变化";
  if (CJK.test(first)) return cut(first.replace(/^Message from .*:$/, ""));
  switch (cls) {
    case "decide":
      return `${task}有一件事要决定`;
    case "unblock":
      return `${task}有任务可以放行`;
    case "run_done":
      return "这一轮的任务都结束了";
    case "batch":
    case "silent":
      return `${task}有新进展`;
    default:
      return `${task}系统消息`;
  }
}

function cut(text: string): string {
  const t = text.trim();
  return t.length > MAX ? `${t.slice(0, MAX)}…` : t;
}
