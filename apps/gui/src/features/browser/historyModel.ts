export type NavAction = "back" | "forward" | "reload";

export type NavHistory = {
  entries: string[];
  index: number;
};

/** Creates an empty navigation history stack for a newly created native webview. */
export const createHistory = (): NavHistory => ({ entries: [], index: -1 });

/** Appends a navigated URL to history, truncating forward entries when branching. */
export function pushHistory(history: NavHistory, url: string): NavHistory {
  if (history.entries[history.index] === url) return history;
  const entries = history.entries.slice(0, history.index + 1);
  entries.push(url);
  return { entries, index: entries.length - 1 };
}

/** Advances or rewinds history index for a navigation step action. */
export function stepHistory(
  history: NavHistory,
  action: NavAction | "stop",
): { next: NavHistory; direction: -1 | 0 | 1 } {
  const direction = action === "back" ? -1 : action === "forward" ? 1 : 0;
  if (history.entries.length === 0 || direction === 0) {
    return { next: history, direction };
  }
  const index = Math.max(0, Math.min(history.entries.length - 1, history.index + direction));
  return { next: { ...history, index }, direction };
}

export const canGoBack = (history: NavHistory): boolean => history.index > 0;
export const canGoForward = (history: NavHistory): boolean =>
  history.index >= 0 && history.index < history.entries.length - 1;
