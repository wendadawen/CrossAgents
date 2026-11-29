import { createContext } from "react";
import type { RunStatus } from "@bindings/RunStatus";
import { isPerson } from "./conversation.ts";

/**
 * What the lead's conversation is doing, as the round's bottom (the 完成 line in Work) needs to
 * know it: whether a turn is running now, and when the person last wrote to it.
 */
export type LeadActivity = { working: boolean; personSentAt?: string };

/** Provided by SessionView around its conversation; the default is a quiet, idle conversation. */
export const LeadStateContext = createContext<LeadActivity>({ working: false });

/** The round's title on the line: 第 N 轮做完了 / 第 N 轮在收尾 (no N: plain 做完了 / 在收尾). */
export function roundEndTitle(n: number, closing: boolean): string {
  if (n <= 0) return closing ? "在收尾" : "做完了";
  return closing ? `第 ${n} 轮在收尾` : `第 ${n} 轮做完了`;
}

/** The last message the person (their words or an answer; not an agent, a notice or a withdrawn one) sent to the conversation. */
export function lastPersonSentAt(
  turns: ReadonlyArray<{ sent_at: string; from: { kind: string } | null; withdrawn?: boolean }>,
): string | undefined {
  for (let i = turns.length - 1; i >= 0; i--) {
    const turn = turns[i];
    if (turn.withdrawn) continue;
    if (isPerson(turn.from)) return turn.sent_at;
  }
  return undefined;
}

/**
 * Whether a finished round's line folds to a small row: only once it is completed, and then
 * when the lead is working again or the person has written after the run last changed.
 */
export function shouldFold(input: { status: RunStatus; updatedAt: string; activity: LeadActivity }): boolean {
  if (input.status !== "completed") return false;
  if (input.activity.working) return true;
  const sent = input.activity.personSentAt ? Date.parse(input.activity.personSentAt) : NaN;
  const updated = Date.parse(input.updatedAt);
  return Number.isFinite(sent) && Number.isFinite(updated) && sent > updated;
}

/** The per-run memory of a person who folded the line by hand. */
export type FoldStore = { getItem(key: string): string | null; setItem(key: string, value: string): void };

const foldKey = (runId: string) => `ending-banner.folded.${runId}`;

function browserStore(): FoldStore | null {
  try {
    return globalThis.localStorage ?? null;
  } catch {
    return null;
  }
}

/** Whether the person folded this run's line by hand. Storage may be missing or blocked. */
export function readFolded(runId: string, store: FoldStore | null = browserStore()): boolean {
  try {
    return store?.getItem(foldKey(runId)) === "1";
  } catch {
    return false;
  }
}

export function writeFolded(runId: string, folded: boolean, store: FoldStore | null = browserStore()): void {
  try {
    store?.setItem(foldKey(runId), folded ? "1" : "0");
  } catch {
    // Storage blocked: the line still folds for this visit.
  }
}
