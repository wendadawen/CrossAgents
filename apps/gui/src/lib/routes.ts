export type RootTab = "chats" | "todos" | "nodes" | "settings";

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

/** Which of the 4 top-level destinations owns `route`. */
export function activeRootTab(route: readonly string[]): RootTab {
  const section = route[0] ?? "";
  switch (section) {
    case "todos":
      return "todos";
    case "nodes":
    case "git":
    case "usage":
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
  if (section === "todos" || section === "nodes") return false;
  if (section === "settings") return Boolean(second);
  if (section === "agents") return true;
  if (section === "new" || section === "s" || section === "w" || section === "work" || section === "runs") {
    return true;
  }
  if (
    section === "git" ||
    section === "usage" ||
    section === "expertise" ||
    section === "lessons" ||
    section === "extensions" ||
    section === "ext"
  ) {
    return true;
  }
  return false;
}

export function backTargetForTab(tab: RootTab): string[] {
  switch (tab) {
    case "todos":
      return ["todos"];
    case "nodes":
      return ["nodes"];
    case "settings":
      return ["settings"];
    default:
      return [];
  }
}
