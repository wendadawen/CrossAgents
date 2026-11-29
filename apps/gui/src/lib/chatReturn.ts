// Where 「对话」 comes back to. Leaving the conversation for 设置 (or 待办, 节点) unmounts it; tapping
// 「对话」 again used to go to `#/` (the new-session home), so the half-written message looked lost
// until the sidebar was tapped again. This remembers the last detail page that belongs to the
// 对话 tab, so 「对话」 can return there. Pure apart from the storage calls, which take the store as
// an argument so the rules are tested without a page (chatReturn.test.ts).

/** Where the remembered route is kept between reloads of this tab. */
export const CHAT_RETURN_KEY = "crossagents.chatReturn";

/** A minimal sessionStorage; every call is guarded, so a stub in a test needs only these. */
export type Store = Pick<Storage, "getItem" | "setItem" | "removeItem">;

/**
 * Whether `route` is a detail page of the 对话 tab that is worth coming back to:
 * a conversation (`s/<id>`), a workspace (`w/<key>`), a work group (`work/<id>[/<round>]`) or
 * a run (`runs/<id>`). The bare root, the new-session form (`new`) and the other tabs are not.
 */
export function isChatReturnRoute(route: readonly string[]): boolean {
  const [section = "", second = ""] = route;
  if (!second) return false;
  return section === "s" || section === "w" || section === "work" || section === "runs";
}

let remembered: string[] | null = null;

/** Records `route` when it is a 对话 detail page; other routes leave the memory as it is. */
export function rememberChatRoute(route: readonly string[], store?: Store): void {
  if (!isChatReturnRoute(route)) return;
  remembered = [...route];
  try {
    store?.setItem(CHAT_RETURN_KEY, JSON.stringify(remembered));
  } catch {
    // Storage full or blocked: the in-memory copy still serves this page's lifetime.
  }
}

/** The remembered 对话 route, from memory first and then from storage. `null` when there is none. */
export function recalledChatRoute(store?: Store): string[] | null {
  if (remembered) return remembered;
  try {
    const raw = store?.getItem(CHAT_RETURN_KEY);
    if (!raw) return null;
    const parsed: unknown = JSON.parse(raw);
    const ok = Array.isArray(parsed) && parsed.every((p) => typeof p === "string");
    if (ok && isChatReturnRoute(parsed as string[])) {
      remembered = parsed as string[];
      return remembered;
    }
  } catch {
    // Unreadable or not JSON: treat as nothing remembered.
  }
  return null;
}

/**
 * The route 「对话」 should open. With nothing remembered, or a conversation that no longer exists
 * (`exists` says so for its id), it is the root `[]`, which is the new-session home.
 */
export function chatsReturnTarget(
  recalled: readonly string[] | null,
  exists: (segment: string) => boolean = () => true,
): string[] {
  if (!recalled || !isChatReturnRoute(recalled)) return [];
  const [section, second] = recalled;
  if (section === "s" && !exists(second)) return [];
  return [...recalled];
}

/** Forgets the memory (tests and sign-out). */
export function forgetChatRoute(store?: Store): void {
  remembered = null;
  try {
    store?.removeItem(CHAT_RETURN_KEY);
  } catch {
    // Nothing to clear.
  }
}

/** The tab's sessionStorage, or `undefined` where the page has none (no window, or blocked). */
export function browserSession(): Store | undefined {
  try {
    return typeof window !== "undefined" ? window.sessionStorage : undefined;
  } catch {
    return undefined;
  }
}
