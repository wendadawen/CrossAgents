// Asking the conversation list to open and focus its search (⌘K / Ctrl+K, the menu bar). The
// list may not be on screen yet when asked (a detail page on a phone, a hidden list), so the
// ask waits until a list is there to take it.

const listeners = new Set<() => void>();
/** When the last ask came; a list that mounts shortly after (the ask navigated to it) still takes it. */
let askedAt = -Infinity;
const FRESH_MS = 1500;

/** Opens the list's search field (expanding it where it hides behind an icon) and focuses it. */
export function requestConvSearch() {
  askedAt = Date.now();
  listeners.forEach((l) => l());
}

/** The list listens; `take` is called at once when an ask has just been made. */
export function onConvSearch(take: () => void): () => void {
  listeners.add(take);
  if (Date.now() - askedAt < FRESH_MS) take();
  return () => listeners.delete(take);
}

/** Whether the list is off screen behind a page: a narrow container showing a page pushed on the list. */
export function listCovered(): boolean {
  const list = document.querySelector(".frame-list");
  // Folded away by the person (Ctrl+B) is another matter: the caller unfolds it.
  if (!list || document.querySelector('.frame[data-list="hidden"]')) return false;
  return getComputedStyle(list).display === "none";
}
