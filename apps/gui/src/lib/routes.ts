export type RootTab = "chats" | "todos" | "usage" | "nodes" | "settings";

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

export function buildHash(...parts: string[]): string {
  return "/" + parts.map(encodeURIComponent).join("/");
}

/** Which of the 5 top-level destinations owns `route`. */
export function activeRootTab(route: readonly string[]): RootTab {
  const section = route[0] ?? "";
  switch (section) {
    case "todos":
      return "todos";
    case "usage":
      return "usage";
    case "nodes":
    case "git":
    case "expertise":
    case "lessons":
    case "extensions":
    case "ext":
      return "nodes";
    case "settings":
    case "agents":
      return "settings";
    default:
      return "chats";
  }
}

/**
 * Whether `route` represents a pushed detail / sub-page inside the active tab
 * (on narrow viewports this hides the root list & bottom tab bar and shows a single back header).
 */
export function isDetailRoute(route: readonly string[]): boolean {
  const [section = "", second] = route;
  if (!section) return false;
  if (section === "todos" || section === "usage" || isToolRoot(route)) return false;
  if (section === "settings") return Boolean(second);
  if (section === "agents") return true;
  if (section === "new" || section === "s" || section === "w" || section === "work" || section === "runs") {
    return true;
  }
  return section === "extensions" || section === "ext";
}

/** The 工具 pages that carry its tabs and keep the tab bar: Git, 偏好, 经验, 扩展 (the list), 节点. */
export function isToolRoot(route: readonly string[]): boolean {
  const [section = "", second] = route;
  if (section === "extensions") return !second;
  return section === "git" || section === "expertise" || section === "lessons" || section === "nodes";
}

export function backTargetForTab(tab: RootTab): string[] {
  switch (tab) {
    case "todos":
      return ["todos"];
    case "usage":
      return ["usage"];
    // 偏好 is always on; 工具's own link prefers Git when it is (views/ToolTabs.tsx).
    case "nodes":
      return ["expertise"];
    case "settings":
      return ["settings"];
    default:
      return [];
  }
}

/**
 * Semantic parent route for back navigation (`null` at the app root `#/`).
 * Keeps transient detail pages from ping-ponging and steps hierarchically out of nested views.
 */
export function parentRouteOf(route: readonly string[]): string[] | null {
  const [section = "", second, third] = route;
  if (!section) return null;
  if (section === "todos" || section === "usage" || isToolRoot(route)) return [];
  if (section === "settings") return second ? ["settings"] : [];
  if (section === "agents") return ["settings"];
  if (section === "ext") return ["extensions"];
  if (section === "extensions") return ["extensions"];
  if (section === "runs") {
    if (second && third && (third === "tasks" || third === "delete" || third === "graph")) {
      return ["runs", second];
    }
    return backTargetForTab("chats");
  }
  if (section === "work") {
    if (second && third) return ["work", second];
    return backTargetForTab("chats");
  }
  if (isDetailRoute(route)) return backTargetForTab(activeRootTab(route));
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
  if (prevDetail && nextDetail && activeRootTab(prev) === activeRootTab(next)) {
    if (next.length > prev.length) return "push";
    if (next.length < prev.length) return "pop";
  }
  return "tab";
}
