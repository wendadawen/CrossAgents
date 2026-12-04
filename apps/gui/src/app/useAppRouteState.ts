import { useEffect } from "react";
import { type BrowserOwner, visibleDock } from "../lib/browserTabs";
import { shownTab } from "../lib/docks";
import { useFeatureSupport } from "../lib/features";
import { useHosts } from "../lib/useHosts";
import { usePlatform } from "../platform";
import { useTabShows } from "../shell/terminal";
import { useWorkContext } from "../lib/useWorkContext";
import { isWebTab, type TabId } from "../state/paneTypes";
import { closeTools, useLayout, useToolViewer } from "../state/panes";
import { replaceNavigate, useRouteTransition } from "../state/router";
import { useSidebar } from "../state/sidebarState";
import { needsShellHeader, redirectOf, screenOf, showsDetail } from "./routes";

export type DockTools = {
  follow?: string;
  viewer: BrowserOwner | null;
  run?: string;
  onClose: () => void;
};

/** Derives route navigation, dock visibility, layout flags, and tool-column targets for `App`. */
export function useAppRouteState() {
  const { route, direction, key: transitionKey } = useRouteTransition();
  const [section, a, b, c] = route;
  const { state, scope, peek } = useLayout();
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

  const activeSection = redirect ? "" : section;
  const conversationRoute = (activeSection === "s" || activeSection === "work") && !!a;
  const agent = conversationRoute && (scope.hostId === activeHostId || (__MOCK__ && scope.hostId === "unpaired" && !activeHostId))
    ? context.agents.data?.find((agent) => agent.id === follow && !agent.archived_at)
    : undefined;
  const viewer = useToolViewer(scope, agent?.id ?? null);
  const terminalShows = useTabShows();
  const ownerOf = (tab: TabId) => isWebTab(tab) ? state.web[tab]?.owner : undefined;
  const right = visibleDock(state.docks.right, scope, viewer, ownerOf, terminalShows);
  const bottom = visibleDock(state.docks.bottom, scope, viewer, ownerOf, terminalShows);
  const bottomShows = bottom.open && bottom.tabs.length > 0;
  const bottomTab = shownTab(bottom);

  let tools: DockTools | null = null;
  if ((activeSection === "s" || activeSection === "work") && a) {
    tools = { follow, viewer, run: workRun, onClose: closeTools };
  }

  const panelOpen = !!tools && (wide ? right.open && right.tabs.length > 0 : right.open || peek);
  const below = wide && !!tools && bottomShows;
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
