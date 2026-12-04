// Where a 待办 link lands in a conversation (`#/s/<agent>/questions/<item id>`), and what the
// conversation can say about it. Pure, so the rules are tested without a page
// (questionRoute.test.ts).
//
// The link is built from the item (TodosView: `navigate("s", item.from, "questions", item.id)`),
// so the item is found by its id, which the hub makes unique. Matching the agent as well would
// turn any difference between the link's key and the item's `from` into a false 「找不到」.

import type { HumanItem } from "@bindings/HumanItem";

/** Defaults taken within this long stay visible, so you can still decide otherwise. */
export const RECENT_MS = 24 * 3600 * 1000;

/** Open questions and notices, newest first, then recent defaults. */
export function pending(items: readonly HumanItem[], now = Date.now()): HumanItem[] {
  const open = items.filter((i) => i.status === "open");
  const defaulted = items.filter((i) => i.status === "defaulted" && i.action !== "approval" && now - new Date(i.answered_at ?? i.created_at).getTime() < RECENT_MS);
  return [...open, ...defaulted];
}

/**
 * - `none`: no 待办 in the link.
 * - `loading`: the list is not here yet (or is being read again). Nothing is wrong yet.
 * - `failed`: the list could not be read; say so, with the reason, rather than 「找不到」.
 * - `open`: the item is on the list and still waiting for an answer.
 * - `handled`: the item is on the list but no longer waits (answered, dismissed, or a default
 *   older than RECENT_MS). Not an error: the person already dealt with it.
 * - `missing`: the list is read and has no such item (never existed here, or was removed).
 */
export type QuestionLookup = "none" | "loading" | "failed" | "open" | "handled" | "missing";

export function lookupQuestion(input: {
  id?: string;
  items?: readonly HumanItem[];
  loading: boolean;
  error?: string;
  now?: number;
}): QuestionLookup {
  const { id, items, loading, error, now = Date.now() } = input;
  if (!id) return "none";
  if (!items) return error ? "failed" : "loading";
  if (loading && !items.length) return "loading";
  const item = items.find((i) => i.id === id);
  if (!item) return "missing";
  return pending(items, now).some((i) => i.id === id) ? "open" : "handled";
}
