// What the shell decides from the route alone (pure).
import { isDetailRoute, isSettingsRoot } from "../lib/routes.ts";

/** The features whose pages a hub may not have. */
export type PageFeature = "git" | "work";

export function featureOf(route: readonly string[]): PageFeature | null {
  const section = route[0] === "settings" ? route[1] : route[0];
  switch (section) {
    case "git":
      return "git";
    case "work":
      return "work";
    default:
      return null;
  }
}

/**
 * Where a route goes instead of showing a page: a page this hub does not have lands on the list.
 * `available` says whether the hub has each page. `null`: show the route as it is.
 */
export function redirectOf(route: readonly string[], available: Record<PageFeature, boolean>): string[] | null {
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
  const [section = ""] = route;
  switch (section) {
    case "new":
      return { title: "新对话" };
    default:
      return null;
  }
}
