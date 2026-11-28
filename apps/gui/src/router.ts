import { useEffect, useState } from "react";
import { dispatchHardwareBack } from "./lib/backStack";
import {
  activeRootTab,
  backTargetForTab,
  buildHash,
  isDetailRoute,
  parentRouteOf,
  parseHash,
  routeTransitionDirection,
  type RootTab,
  type RouteDirection,
} from "./lib/routes";

export {
  activeRootTab,
  backTargetForTab,
  buildHash,
  isDetailRoute,
  parentRouteOf,
  parseHash,
  routeTransitionDirection,
  type RootTab,
  type RouteDirection,
};

export function useRoute(): string[] {
  const [route, setRoute] = useState<string[]>(() => parseHash(window.location.hash));
  useEffect(() => {
    const onChange = () => setRoute(parseHash(window.location.hash));
    window.addEventListener("hashchange", onChange);
    return () => window.removeEventListener("hashchange", onChange);
  }, []);
  return route;
}

export function useRouteTransition(): {
  route: string[];
  direction: RouteDirection;
  key: number;
} {
  const [state, setState] = useState<{
    route: string[];
    direction: RouteDirection;
    key: number;
  }>(() => ({
    route: parseHash(window.location.hash),
    direction: "none",
    key: 0,
  }));

  useEffect(() => {
    const onChange = () => {
      const next = parseHash(window.location.hash);
      setState((prev) => {
        const direction = routeTransitionDirection(prev.route, next);
        if (direction === "none") return prev;
        return {
          route: next,
          direction,
          key: prev.key + 1,
        };
      });
    };
    window.addEventListener("hashchange", onChange);
    return () => window.removeEventListener("hashchange", onChange);
  }, []);

  return state;
}

export function navigate(...parts: string[]) {
  window.location.hash = buildHash(...parts);
}

/** Replaces the current history entry without pushing, firing `hashchange` cleanly. */
export function replaceNavigate(...parts: string[]) {
  const hash = "#" + buildHash(...parts);
  if (window.location.hash === hash) return;
  window.location.replace(hash);
}

/** Steps one semantic level up the hierarchy instead of replaying stale web history. */
export function stepBack(route: readonly string[]) {
  const parent = parentRouteOf(route);
  if (parent !== null) replaceNavigate(...parent);
}

export function backToRoot(route: readonly string[]) {
  const tab = activeRootTab(route);
  replaceNavigate(...backTargetForTab(tab));
}

if (typeof window !== "undefined") {
  (window as Window & { __crossagentsHandleBack?: () => boolean }).__crossagentsHandleBack = () =>
    dispatchHardwareBack(parseHash(window.location.hash), replaceNavigate);
}
