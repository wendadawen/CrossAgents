// What the shell decides from the route alone (pure).
import { isDetailRoute, isSettingsRoot } from "../lib/routes.ts";

/** The features whose pages an older (or refusing) hub does not have. */
export type PageFeature = "git" | "lessons" | "work";

export function featureOf(route: readonly string[]): PageFeature | null {
  const section = route[0] === "settings" ? route[1] : route[0];
  switch (section) {
    case "git":
      return "git";
    case "lessons":
      return "lessons";
    case "work":
      return "work";
    default:
      return null;
  }
}

/**
 * Where an old link goes instead of showing a page: `#/todos` (now 「等你」 at the top of the list),
 * the removed 工作区 overview and 偏好, and the pages this hub does not have (no entry points to them; an old link lands on the list).
 * `available` says whether the hub has each page. `null`: show the route as it is.
 */
export function redirectOf(route: readonly string[], available: Record<PageFeature, boolean>): string[] | null {
  if (route[0] === "todos") return [];
  // The project overview (`#/w/<dir>`) is gone: its files and commit graph live in the panel beside a conversation.
  if (route[0] === "w") return [];
  // 偏好 is gone from 设置.
  if (route[0] === "expertise" || (route[0] === "settings" && route[1] === "expertise")) return ["settings"];
  const feature = featureOf(route);
  if (feature && !available[feature]) return [];
  if (route[0] && MOVED_TO_SETTINGS.includes(route[0])) return ["settings", ...route];
  return null;
}

/** Pages that were their own routes before they moved into 设置 (`#/git` is now `#/settings/git`). */
const MOVED_TO_SETTINGS = ["usage", "git", "lessons", "extensions", "nodes"];

/** On a narrow container: the list is the root page, every other route is pushed on it. */
export function screenOf(route: readonly string[]): "list" | "main" {
  return isDetailRoute(route) ? "main" : "list";
}

/**
 * The old master–detail rules (settings list ↔ one settings page) still key off `ca-is-detail`:
 * set while a page is open, but not on the settings root where the settings list shows.
 */
export function showsDetail(route: readonly string[]): boolean {
  return isDetailRoute(route) && !isSettingsRoot(route);
}

/** Pages with no header of their own on a narrow container get the shell's back header. */
export function needsShellHeader(route: readonly string[]): { title: string } | null {
  const [section = ""] = route;
  switch (section) {
    case "new":
      return { title: "新对话" };
    default:
      return null;
  }
}
