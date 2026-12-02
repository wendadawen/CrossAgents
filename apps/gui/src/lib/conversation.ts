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
