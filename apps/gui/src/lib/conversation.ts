// What the conversation page draws, and where (views/Session.tsx). Pure, so the rules are
// tested without a page (conversation.test.ts).

import type { MessageSource } from "@bindings/MessageSource";
import type { MessageReceipt } from "@bindings/MessageReceipt";

type Sender = MessageSource | null | undefined;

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

/** Every persisted receipt has its own chronological row. */
export const inConversation = (_receipt: MessageReceipt) => true;

export const isNotice = (from: Sender) => !!from && from.kind === "notice";

/** Membership comes from the ordered inbox, independently of execution or page contents. */
export const inNextUp = (receipt: MessageReceipt, pending: readonly string[]) => pending.includes(receipt.message_id);
export const inQueue = inNextUp;

/** A question the person answered, as the conversation shows it: the question, then their answer. */
export type AnsweredQuestion = { question: string; answer: string; defaulted?: string };

/** The question and answer a message carries, when it is the person's answer to a question. */
export function answerOf(from: Sender): AnsweredQuestion | undefined {
  if (!from || from.kind !== "answer") return undefined;
  return { question: from.question, answer: from.answer, ...(from.defaulted ? { defaulted: from.defaulted } : {}) };
}

/** The questions and notices above this conversation's input: only the ones its own agent sent. */
export function questionsFrom<T extends { from: string }>(items: readonly T[], agentId: string | undefined): T[] {
  return agentId === undefined ? [...items] : items.filter((item) => item.from === agentId);
}
