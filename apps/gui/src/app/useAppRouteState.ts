import { useEffect } from "react";
import { api } from "../api";
import { shownTab } from "../lib/docks";
import { useFeatureSupport } from "../lib/features";
import { useHosts } from "../lib/useHosts";
import { usePlatform } from "../platform";
import { useTabShows } from "../shell/terminal";
import { useHubData, useWorks } from "../state/hub";
import { useAgents } from "../state/agents";
import { closeTools, openTool, routeTool, useLayout } from "../state/panes";
import { replaceNavigate, useRouteTransition } from "../state/router";
import { useSidebar } from "../state/sidebarState";
import { needsShellHeader, redirectOf, screenOf, showsDetail } from "./routes";

export type DockTools = {
  follow?: string;
  task?: { run: string; task: string };
  run?: string;
  onClose: () => void;
  onCloseTask?: () => void;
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

  const workRoute = section === "work" ? a : undefined;
  const workInfo = useHubData(
    () => (workRoute ? api.getWork(workRoute) : Promise.resolve(null)),
    [workRoute],
    (e) => e.type.startsWith("run.") || e.type.startsWith("work."),
  );
  const workHere = workRoute && workInfo.data?.work.id === workRoute ? workInfo.data : undefined;
  const workRun = b ?? workHere?.runs.slice().sort((x, y) => x.created_at.localeCompare(y.created_at)).pop()?.id;

  const graphRoute = section === "work" && c === "graph" ? a : undefined;
  useEffect(() => {
    if (graphRoute) openTool("graph");
  }, [graphRoute]);

  const routeTask = section === "work" && a && c && c !== "graph" && c !== "delete" ? c : undefined;
  useEffect(() => {
    if (routeTask) routeTool("task");
  }, [routeTask]);

  const work = useFeatureSupport("work");
  const has = (f: { known: boolean; show: boolean; disabled: boolean }) => !(f.known && (!f.show || f.disabled));
  const listed = useAgents().data;
  const groups = useWorks(has(work)).data;
  const session = section === "s" && !b ? listed?.find((agent) => agent.id === a) : undefined;
  const owner = session?.session_domain === "team" && session.team_work_id
    ? groups?.find((group) => group.id === session.team_work_id && group.lead === session.id)
    : undefined;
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
  if (activeSection === "s" && a) {
    tools = { follow: a, onClose: closeTools };
  } else if (activeSection === "work" && a) {
    tools =
      routeTask && workRun
        ? {
            task: { run: workRun, task: routeTask },
            follow: workHere?.work.lead,
            run: workRun,
            onClose: () => {
              closeTools();
              replaceNavigate("work", a, ...(b ? [b] : []));
            },
            onCloseTask: () => replaceNavigate("work", a, ...(b ? [b] : [])),
          }
        : { follow: workHere?.work.lead, run: workRun, onClose: closeTools };
  }

  const { right, bottom } = docks;
  const taskOnRight = !!routeTask && right.tabs.includes("task");
  const panelOpen = !!tools && (wide ? (right.open || taskOnRight) && right.tabs.some(shows) : right.open || peek || taskOnRight);
  const below = wide && !!tools && bottom.open && bottom.tabs.some(shows);
  const listHidden = !narrow && !sidebar.docked;

  return {
    route,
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
