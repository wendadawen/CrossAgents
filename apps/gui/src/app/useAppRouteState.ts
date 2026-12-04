import { useEffect } from "react";
import { type BrowserOwner, visibleDock } from "../lib/browserTabs";
import { shownTab } from "../lib/docks";
import { useFeatureSupport } from "../lib/features";
import { useHosts } from "../lib/useHosts";
import { usePlatform } from "../platform";
import { useTabShows } from "../shell/terminal";
import { useWorkContext } from "../lib/useWorkContext";
import { isWebTab, type TabId } from "../state/paneTypes";
import { closeTools, openTool, openTools, useLayout, useToolViewer } from "../state/panes";
import { replaceNavigate, useRouteTransition } from "../state/router";
import { useSidebar } from "../state/sidebarState";
import type { TeamPaneTarget } from "../features/team";
import { WorkRoundEnding } from "../views/WorkRoundEnding";
import { needsShellHeader, redirectOf, screenOf, showsDetail } from "./routes";

export type DockTools = {
  follow?: string;
  viewer: BrowserOwner | null;
  run?: string;
  team: TeamPaneTarget | null;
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
  const routeQuestion = context.target.questionId;
  const teamAvailable = Boolean(context.target.workId);
  const teamReady = teamAvailable && workHere?.work.id === context.target.workId;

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
  useEffect(() => {
    if (conversationRoute && teamReady && (routeTask || routeQuestion)) openTool("team");
  }, [scope, conversationRoute, teamReady, a, b, routeTask, routeQuestion]);
  const agent = conversationRoute && (scope.hostId === activeHostId || (__MOCK__ && scope.hostId === "unpaired" && !activeHostId))
    ? context.agents.data?.find((agent) => agent.id === follow && !agent.archived_at)
    : undefined;
  const viewer = useToolViewer(scope, agent?.id ?? null);
  const terminalShows = useTabShows();
  const ownerOf = (tab: TabId) => isWebTab(tab) ? state.web[tab]?.owner : undefined;
  const right = visibleDock(state.docks.right, scope, viewer, ownerOf, (tab) => (tab !== "team" || teamAvailable) && terminalShows(tab));
  const bottom = visibleDock(state.docks.bottom, scope, viewer, ownerOf, terminalShows);
  const bottomShows = bottom.open && bottom.tabs.length > 0;
  const bottomTab = shownTab(bottom);

  const closePanel = () => {
    closeTools();
    if (!teamAvailable || !(routeTask || routeQuestion)) return;
    if (activeSection === "work" && a && b) replaceNavigate("work", a, b);
    else if (activeSection === "s" && a) {
      const round = context.requestedRound ?? workRun;
      replaceNavigate("s", a, ...(round ? ["round", round] : []));
    }
  };
  const tools: DockTools | null = conversationRoute
    ? { follow, viewer, run: workRun, team: teamAvailable ? { context, selectedTask: routeTask, RoundEnding: WorkRoundEnding } : null, onClose: closePanel }
    : null;
  const panelOpen = Boolean(tools && ((right.open && right.tabs.length > 0) || (!wide && peek && right.tabs.length + bottom.tabs.length > 0)));
  const toolControl = { open: panelOpen, toggle: () => {
    if (!tools) return;
    if (panelOpen) closePanel();
    else openTools(right.tabs, bottom.tabs);
  } };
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
    direction,
    transitionKey,
    hosts,
    activeHostId,
    bottomShows,
    bottomTab: bottomTab ?? null,
    tools,
    panelOpen,
    toolControl,
    below,
    listHidden,
    screen: screenOf(route),
    detail: showsDetail(route),
    shellHeader: narrow ? needsShellHeader(route) : null,
    onClosePanel: closePanel,
  };
}
