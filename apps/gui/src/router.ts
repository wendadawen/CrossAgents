import { useEffect, useState } from "react";
import {
  activeRootTab,
  backTargetForTab,
  buildHash,
  isDetailRoute,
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

export function backToRoot(route: readonly string[]) {
  const tab = activeRootTab(route);
  navigate(...backTargetForTab(tab));
}
