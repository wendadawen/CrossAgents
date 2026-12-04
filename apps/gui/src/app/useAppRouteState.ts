import { useEffect } from "react";
import { shownTab } from "../lib/docks";
import { useFeatureSupport } from "../lib/features";
import { useHosts } from "../lib/useHosts";
import { usePlatform } from "../platform";
import { useTabShows } from "../shell/terminal";
import { useWorkContext } from "../lib/useWorkContext";
import { closeTools, useLayout } from "../state/panes";
import { replaceNavigate, useRouteTransition } from "../state/router";
import { useSidebar } from "../state/sidebarState";
import { needsShellHeader, redirectOf, screenOf, showsDetail } from "./routes";

export type DockTools = {
  follow?: string;
  run?: string;
  onClose: () => void;
};

/** Derives route navigation, dock visibility, layout flags, and tool-column targets for `App`. */
export function useAppRouteState() {
  const { route, direction, key: transitionKey } = useRouteTransition();
  const [section, a, b, c] = route;
  const { state, peek } = useLayout();
  const { layout } = usePlatform();
  const narrow = layout === "narrow";
  const wide = layout === "wide";
  const sidebar = useSidebar();

  const context = useWorkContext(route);
  const workHere = context.detail.data;
  const workRun = context.selected?.id;
  const follow = context.target.agentId ?? workHere?.work.lead;

  const routeTask = section === "work" && a && c && c !== "delete" ? c : section === "s" && b === "round" ? route[4] : undefined;
  const routeQuestion = section === "s" && b === "questions" ? c : undefined;
  useEffect(() => {
    if (routeTask || routeQuestion) closeTools();
  }, [a, b, routeTask, routeQuestion]);

  const work = useFeatureSupport("work");
  const has = (f: { known: boolean; show: boolean; disabled: boolean }) => !(f.known && (!f.show || f.disabled));
  const owner = section === "s" && !b && a === workHere?.work.lead ? workHere?.work : undefined;
  const redirect = owner ? ["work", owner.id] : redirectOf(route, { work: has(work) });
  useEffect(() => {
    if (redirect) replaceNavigate(...redirect);
  }, [redirect?.join("/")]);

  const { hosts, activeHostId } = useHosts();

  const shows = useTabShows();
  const docks = state.docks;
  const bottomShows = docks.bottom.open && docks.bottom.tabs.some(shows);
  const bottomTab = shownTab({ ...docks.bottom, tabs: docks.bottom.tabs.filter(shows) });

  let tools: DockTools | null = null;
  const activeSection = redirect ? "" : section;
  if ((activeSection === "s" || activeSection === "work") && a) {
    tools = { follow, run: workRun, onClose: closeTools };
  }

  const { right, bottom } = docks;
  const panelOpen = !!tools && (wide ? right.open && right.tabs.some(shows) : right.open || peek);
  const below = wide && !!tools && bottom.open && bottom.tabs.some(shows);
  const listHidden = !narrow && !sidebar.docked;

  return {
    route,
    context,
    section,
    a,
    b,
    c,
    redirect,
    routeTask,
    direction,
    transitionKey,
    hosts,
    activeHostId,
    bottomShows,
    bottomTab: bottomTab ?? null,
    tools,
    panelOpen,
    below,
    listHidden,
    screen: screenOf(route),
    detail: showsDetail(route),
    shellHeader: narrow ? needsShellHeader(route) : null,
    onClosePanel: closeTools,
  };
}
