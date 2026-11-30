export function parseHash(hash: string): string[] {
  return hash
    .replace(/^#\/?/, "")
    .split("/")
    .filter(Boolean)
    .map((part) => {
      try {
        return decodeURIComponent(part);
      } catch {
        return part;
      }
    });
}

/**
 * Where a round (and one of its tasks) is shown: its work group's page on that round. A round
 * with no group (from before work groups) has only its Leader's conversation.
 */
export function runHash(run: { id: string; work_id?: string | null; planner: string }, task?: string): string {
  if (run.work_id) return "#" + buildHash("work", run.work_id, run.id, ...(task ? [task] : []));
  return "#" + buildHash("s", run.planner);
}

export function buildHash(...parts: string[]): string {
  return "/" + parts.map(encodeURIComponent).join("/");
}

/**
 * Whether `route` is a screen pushed on the conversation list (`#/` is the list itself). On a
 * narrow container the list is the root page and everything else is pushed on it; the old
 * `#/todos` is gone (it redirects to the list, app/routes.ts).
 */
export function isDetailRoute(route: readonly string[]): boolean {
  const [section = ""] = route;
  return Boolean(section) && section !== "todos";
}

/** The settings page with no sub-page open: on a narrow container it shows the settings list. */
export function isSettingsRoot(route: readonly string[]): boolean {
  return route[0] === "settings" && !route[1];
}

/**
 * Semantic parent route for back navigation (`null` at the app root `#/`).
 * Keeps transient detail pages from ping-ponging and steps hierarchically out of nested views.
 */
export function parentRouteOf(route: readonly string[]): string[] | null {
  const [section = "", second, third] = route;
  if (!section) return null;
  if (section === "settings") return third ? ["settings", second] : second ? ["settings"] : [];
  if (section === "agents") return ["settings"];
  if (section === "ext") return ["settings", "extensions"];
  if (section === "runs") {
    if (second && third && (third === "tasks" || third === "delete" || third === "graph")) {
      return ["runs", second];
    }
    return [];
  }
  if (section === "work") {
    if (second && third) return ["work", second];
    return [];
  }
  return [];
}

export type RouteDirection = "push" | "pop" | "tab" | "none";

/**
 * Classifies a hash route change so mobile views can animate with iOS push/pop/tab motion.
 */
export function routeTransitionDirection(
  prev: readonly string[],
  next: readonly string[],
): RouteDirection {
  if (prev.length === next.length && prev.every((seg, i) => seg === next[i])) {
    return "none";
  }
  const prevDetail = isDetailRoute(prev);
  const nextDetail = isDetailRoute(next);
  if (!prevDetail && nextDetail) return "push";
  if (prevDetail && !nextDetail) return "pop";
  if (prevDetail && nextDetail) {
    if (next.length > prev.length) return "push";
    if (next.length < prev.length) return "pop";
  }
  return "tab";
}
