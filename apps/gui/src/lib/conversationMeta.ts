/** Context meter, token formatting, agent header status word, and transcript pagination helpers. */

/**
 * How full the context window is, for the header's ring: a whole percent (never over 100),
 * whether it is high enough to warn (≥ 80%), and the tokens for the hover text.
 */
export function contextLevel(usage: { used: number; size: number } | null | undefined): { pct: number; high: boolean; tokens: string } | undefined {
  if (!usage || usage.size <= 0) return undefined;
  const pct = Math.min(100, Math.max(0, Math.round((usage.used / usage.size) * 100)));
  return { pct, high: pct >= 80, tokens: `${tokenCount(usage.used)} / ${tokenCount(usage.size)} tokens` };
}

/** 76k, 1.2M, 950: the way a token count is written in the header's hover text. */
export function tokenCount(n: number): string {
  if (n >= 1e6) return `${trim(n / 1e6)}M`;
  if (n >= 1000) return `${trim(n / 1000)}k`;
  return `${Math.round(n)}`;
}

const trim = (n: number) => (n >= 100 ? `${Math.round(n)}` : `${Number(n.toFixed(1))}`);

/** The agent's state as one word in the header; nothing when it is idle or simply stopped. */
export function agentStateWord(status: string): { word: string; tone: "act" | "back" } | undefined {
  if (status === "running" || status === "starting") return { word: "在做", tone: "act" };
  if (status === "error") return { word: "出错", tone: "back" };
  return undefined;
}

type EntryLike = { kind: "turn"; message_id: string; seq: number } | { kind: string; id: string; seq: number };

const keyOf = (entry: EntryLike) => (entry.kind === "turn" ? (entry as { message_id: string }).message_id : (entry as { id: string }).id);

/**
 * `entries` with the `earlier` page fetched before them in front. Entries already present are
 * never repeated.
 */
export function withEarlier<T extends EntryLike>(entries: T[], earlier: readonly T[]): T[] {
  if (!Array.isArray(earlier) || !earlier.length) return entries;
  const have = new Set(entries.map(keyOf));
  const before = earlier.filter((entry) => !have.has(keyOf(entry)));
  return before.length ? [...before, ...entries] : entries;
}

type Paged<T> = { entries: T[]; has_more?: boolean; total_entries?: number };

/**
 * A reloaded last page (`incoming`), with the earlier entries the conversation already scrolled
 * up to (`current`) preserved in front — never dropping already-loaded history on reconnect even
 * if `incoming` moved forward.
 */
export function keepEarlier<T extends EntryLike, P extends Paged<T>>(current: Paged<T> | undefined, incoming: P): P {
  if (!incoming || !Array.isArray(incoming.entries)) return incoming;
  const firstIncoming = incoming.entries[0];
  if (!current || !Array.isArray(current.entries) || !current.entries.length || !firstIncoming) return incoming;
  const incomingKeys = new Set(incoming.entries.map(keyOf));
  const older = current.entries.filter((entry) => entry.seq < firstIncoming.seq && !incomingKeys.has(keyOf(entry)));
  if (!older.length) return incoming;
  return {
    ...incoming,
    entries: [...older, ...incoming.entries],
    has_more: current.has_more ?? incoming.has_more,
  };
}
