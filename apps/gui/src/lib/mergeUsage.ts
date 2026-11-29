// A usage report folded into the last one (docs/design/v4 第 16 点), the same rule the hub
// keeps (crates/hub/src/transcript.rs merge_usage). A driver that does not know the context
// window yet reports `size` 0 — Claude learns it only from the turn's result — and replacing
// the last report with it emptied the ring until the turn ended. So a 0 window keeps the one
// already known, and a report with neither figure only carries tokens and cost. The breakdown
// (`parts`) arrives after the turn; the last one is kept until then.

import type { TranscriptUsage } from "@bindings/TranscriptUsage";

export type UsageReport = Pick<TranscriptUsage, "used" | "size" | "cost_usd" | "tokens">;

export function mergeUsage(prev: TranscriptUsage | null | undefined, next: UsageReport): TranscriptUsage {
  const empty = next.used === 0 && next.size === 0;
  return {
    used: empty ? (prev?.used ?? 0) : next.used,
    size: next.size === 0 ? (prev?.size ?? 0) : next.size,
    cost_usd: next.cost_usd,
    tokens: next.tokens,
    parts: prev?.parts,
  };
}
