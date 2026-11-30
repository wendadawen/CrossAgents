// What the shell decides from the route alone (pure; docs/design/v5 ARCHITECTURE §4.1 第 1 轮).
import { isDetailRoute, isSettingsRoot } from "../lib/routes.ts";

/** The features whose pages an older (or refusing) hub does not have. */
export type PageFeature = "git" | "lessons" | "work";

export function featureOf(route: readonly string[]): PageFeature | null {
  switch (route[0]) {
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
 * Where an old link goes instead of showing a page: `#/todos` (now 「等你」 at the top of the list)
 * and the pages this hub does not have (no entry points to them; an old link lands on the list).
 * `available` says whether the hub has each page. `null`: show the route as it is.
 */
export function redirectOf(route: readonly string[], available: Record<PageFeature, boolean>): string[] | null {
  if (route[0] === "todos") return [];
  const feature = featureOf(route);
  if (feature && !available[feature]) return [];
  return null;
}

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
  const [section = "", a, b] = route;
  switch (section) {
    case "new":
      return { title: "新对话" };
    case "ext":
      return a && b ? { title: "扩展页面" } : null;
    case "usage":
      return { title: "用量" };
    // 工具 pages, until 面板 (round 4) and 设置 (round 5) take them over. 偏好 and 经验 draw their own back button.
    case "git":
    case "nodes":
      return { title: "工具" };
    case "extensions":
      return a ? null : { title: "工具" };
    default:
      return null;
  }
}
