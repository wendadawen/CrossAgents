import { useEffect, useState } from "react";
import { activeRootTab, backTargetForTab, buildHash, isDetailRoute, parseHash, type RootTab } from "./lib/routes";

export { activeRootTab, backTargetForTab, buildHash, isDetailRoute, parseHash, type RootTab };

export function useRoute(): string[] {
  const [route, setRoute] = useState<string[]>(() => parseHash(window.location.hash));
  useEffect(() => {
    const onChange = () => setRoute(parseHash(window.location.hash));
    window.addEventListener("hashchange", onChange);
    return () => window.removeEventListener("hashchange", onChange);
  }, []);
  return route;
}

export function navigate(...parts: string[]) {
  window.location.hash = buildHash(...parts);
}

export function backToRoot(route: readonly string[]) {
  const tab = activeRootTab(route);
  navigate(...backTargetForTab(tab));
}
