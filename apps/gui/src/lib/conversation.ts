// What the conversation page draws, and where (views/Session.tsx). Pure, so the rules are
// tested without a page (conversation.test.ts).

import type { MessageSource } from "@bindings/MessageSource";

type Sender = { kind: string } | MessageSource | null | undefined;

type TurnLike = {
  message_id: string;
  from?: Sender;
  started_at: string | null;
  completed_at: string | null;
};

/** The person's own words: a bubble on the right. Messages recorded before senders were count too. */
export const typedByPerson = (from: Sender) => !from || from.kind === "human";

/**
 * Sent by the person: their own words, or their answer to a question (`kind: "answer"`, which
 * the hub treats like `human` too). Every place that asks 「人发的吗」 uses this, so an answer
 * never reads as an agent's or the orchestrator's message. A missing sender is a message
 * recorded before senders were, which was the person's.
 */
export const isPerson = (from: Sender) => !from || from.kind === "human" || from.kind === "answer";

/** Sent on the person's behalf: stays in the conversation from the moment it is sent, never in 接下来. */
export const sentByPerson = isPerson;

const started = (turn: TurnLike) => !!turn.started_at || !!turn.completed_at;

/** Whether a turn is drawn in the conversation: it started, or the person sent it. */
export const inConversation = (turn: TurnLike) => started(turn) || sentByPerson(turn.from);

/** A system notice (the hub's digest of what the agent asked to hear about): never a queued message. */
export const isNotice = (from: Sender) => !!from && from.kind === "notice";

/**
 * What waits over the input: messages that have not started and that the person did not send.
 * The composer lists them in 排队 (`inQueue`), notices left out.
 */
export const inNextUp = (turn: TurnLike) => !started(turn) && !sentByPerson(turn.from);

/** What 排队 lists: orchestration and teammates' messages that have not started. Never a notice. */
export const inQueue = (turn: TurnLike) => inNextUp(turn) && !isNotice(turn.from);

/** A question the person answered, as the conversation shows it: the question, then their answer. */
export type AnsweredQuestion = { question: string; answer: string; defaulted?: string };

/** The question and answer a message carries, when it is the person's answer to a question. */
export function answerOf(from: Sender): AnsweredQuestion | undefined {
  if (!from || from.kind !== "answer") return undefined;
  const a = from as Extract<MessageSource, { kind: "answer" }>;
  return { question: a.question, answer: a.answer, ...(a.defaulted ? { defaulted: a.defaulted } : {}) };
}

/** The questions and notices above this conversation's input: only the ones its own agent sent. */
export function questionsFrom<T extends { from: string }>(items: readonly T[], agentId: string | undefined): T[] {
  return agentId === undefined ? [...items] : items.filter((item) => item.from === agentId);
}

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
