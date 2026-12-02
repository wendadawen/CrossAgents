// What the context meter shows, as pure functions of the agent's usage: a percentage ring when
// the window is known, the plain token count when only the usage is (a model whose CLI and
// vendor never report its window), nothing when there is no usage at all.

import { contextLevel, tokenCount } from "../../lib/conversationMeta.ts";

export type ContextMeter =
  | { kind: "ring"; pct: number; high: boolean; text: string; title: string; aria: string }
  | { kind: "count"; pct: 0; high: false; count: string; text: string; title: string; aria: string };

export const NO_WINDOW_NOTE = "这个模型没报上下文上限";

/** The header meter for `usage`; undefined while the agent has reported nothing. */
export function contextMeter(usage: { used: number; size: number } | null | undefined): ContextMeter | undefined {
  const level = contextLevel(usage);
  if (level) {
    return { kind: "ring", pct: level.pct, high: level.high, text: `上下文 ${level.pct}%`, title: level.tokens, aria: `上下文 ${level.pct}%，${level.tokens}` };
  }
  if (usage && usage.used > 0) {
    const used = tokenCount(usage.used);
    return { kind: "count", pct: 0, high: false, count: used, text: `上下文 ${used}`, title: `已用 ${used} tokens，${NO_WINDOW_NOTE}`, aria: `上下文 已用 ${used} tokens，${NO_WINDOW_NOTE}` };
  }
  return undefined;
}

/** Whether the popup has usage to show: a window, or at least tokens used. */
export function hasContextUsage<T extends { used: number; size: number }>(usage: T | null | undefined): usage is T {
  return !!usage && (usage.size > 0 || usage.used > 0);
}
