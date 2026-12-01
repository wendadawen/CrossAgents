import { useEffect, useRef, useState, type PointerEvent as ReactPointerEvent, type ReactNode } from "react";
import { api, getBridge } from "./api";
import { useHubData, useSharedHubResource, useVersionMismatch, type VersionMismatch } from "./hub";
import { closeBeside, closeBottom, closeTools, focusSession, focusedOf, openTool, routeTool, setRatio, useLayout, usePanes } from "./panes";
import { shownTab } from "./lib/docks";
import { FileViewerHost } from "./FileViewer";
import { TabDragLayer } from "./tabs";
import { TerminalHydrate, TerminalProblem, TerminalScope, toggleTerminal, useTabShows } from "./terminal";
import { BrowserHost } from "./features/browser";
import { startNew } from "./menubar";
import { toggleRail } from "./rail";
import { useSystemNotices } from "./notify";
import { buildHash, navigate, replaceNavigate, stepBack, useRouteTransition } from "./router";
import { ConversationListPage } from "./features/conversation-list";
import { useRunTree } from "./runTree";
import { NarrowBackButton } from "./shell/BackButton";
import { Titlebar, inDesktop, toggleSidebar, useSidebar } from "./titlebar";
import { ToolColumn } from "./ToolColumn";
import { BOTTOM, COLLAPSE, dragBottom, setBottomHeight, useBottomHeight } from "./lib/widths";
import { HomeView } from "./views/Home";
import { RunRedirect } from "./views/Run";
import { SessionView } from "./views/Session";
import { SettingsView } from "./views/Settings";
import { WorkView } from "./views/Work";
import { useFeatureSupport } from "./lib/features";
import { TitleTipLayer } from "./TitleTip";
import { listCovered, requestConvSearch } from "./lib/convSearch";
import { usePlatform } from "./platform";
import { AppShell } from "./app/AppShell";
import { ConnectionBanner, FreshStartBanner, HubStaleBanner, UpdateBanner } from "./app/BannersPage";
import { HubDown } from "./features/settings";
import { startHub, useHubControl } from "./lib/hubControl";
import { needsShellHeader, redirectOf, screenOf, showsDetail } from "./app/routes";
import {
  consumeProgrammaticHostSwitch,
  getSavedHostRoute,
  hostIndexFromShortcut,
  isHostScopedRoute,
  pendingHostSwitchTarget,
  saveHostRoute,
  switchHostWithRoute,
  useHosts,
} from "./lib/useHosts";

export { navigate };

export { useRunTree };

/** Runs whose sessions stay listed under them; finished runs fold theirs away. */
export const ACTIVE_RUN = ["planning", "awaiting_approval", "running", "paused"];

/**
 * Every run `agent` leads, with its tasks, however old: a lead's conversation shows their
 * handoffs, which must not depend on how many runs the sidebar lists.
 */
export function useRunsLedBy(agent: string | undefined) {
  return useSharedHubResource(
    agent ? `runsLed:${agent}` : null,
    async () => {
      if (!agent) return [];
      const { runs } = await api.listRuns();
      return Promise.all(runs.filter((r) => r.planner === agent).map((r) => api.getRun(r.id)));
    },
    (e) => e.type.startsWith("run.") || e.type === "task.handed_off",
  );
}

/** A split half dragged narrower than this closes on release. */
const SPLIT_COLLAPSE = 180;

/** The routed session, and a second one beside it when one is open (single pane in mobile shell). */
function Sessions({ primary, question, messageId, segment, mobileShell }: { primary: string; question?: string; messageId?: string; segment?: string; mobileShell: boolean }) {
  const { beside, ratio } = usePanes();
  const { focus } = useLayout();
  const ref = useRef<HTMLDivElement>(null);
  const [doomed, setDoomed] = useState<"primary" | "beside" | null>(null);
  useEffect(() => { if (question || messageId || segment) focusSession(primary); }, [primary, question, messageId, segment]);
  if (mobileShell || !beside || beside === primary) return <SessionView key={primary} name={primary} questionId={question} focusMessageId={messageId} focusSegment={segment} />;

  /** The left half goes: the one beside becomes the routed session. */
  const closePrimary = () => {
    const targetHash = "#" + buildHash("s", beside);
    if (window.location.hash === targetHash) {
      closeBeside();
      return;
    }
    window.addEventListener("hashchange", () => closeBeside(), { once: true });
    replaceNavigate("s", beside);
  };

  const drag = (e: ReactPointerEvent<HTMLDivElement>) => {
    const box = ref.current?.getBoundingClientRect();
    if (!box || e.button !== 0) return;
    e.preventDefault();
    const start = ratio;
    let side: typeof doomed = null;
    document.body.classList.add("col-resizing");
    const move = (ev: PointerEvent) => {
      const x = ev.clientX - box.left;
      side = x < SPLIT_COLLAPSE ? "primary" : box.width - x < SPLIT_COLLAPSE ? "beside" : null;
      setDoomed(side);
      setRatio(x / box.width);
    };
    const up = () => {
      document.body.classList.remove("col-resizing");
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      setDoomed(null);
      if (!side) return;
      // Closed, not squeezed: the next split opens at the width it had before this drag.
      setRatio(start);
      if (side === "primary") closePrimary();
      else closeBeside();
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
  };

  return (
    <div className={`split ${focusedOf(primary, beside, focus) === beside ? "split-focus-beside" : "split-focus-primary"}`} ref={ref} style={{ gridTemplateColumns: `minmax(0, ${ratio}fr) 6px minmax(0, ${1 - ratio}fr)` }}>
      <div className={`split-session split-primary ${doomed === "primary" ? "doomed" : ""}`}><SessionView key={primary} name={primary} questionId={question} focusMessageId={messageId} focusSegment={segment} onClosePane={closePrimary} /><button className="split-switch" onClick={() => focusSession(beside)}>切换到另一会话</button></div>
      <div className="divider" onPointerDown={drag} onDoubleClick={() => setRatio(0.5)} title="拖动调整宽度，双击平分；拖到边上关闭那一栏" role="separator" aria-orientation="vertical" />
      <div className={`split-session split-beside ${doomed === "beside" ? "doomed" : ""}`}><SessionView key={beside} name={beside} onClose={closeBeside} /><button className="split-switch" onClick={() => focusSession(primary)}>切换到另一会话</button></div>
    </div>
  );
}

/** In place of every page while the hub speaks another API version: nothing else is safe to show. */
function VersionMismatchView({ hub, gui }: VersionMismatch) {
  return (
    <div className="version-mismatch" role="alert">
      <h2>hub 与 GUI 版本不匹配</h2>
      <p>
        hub 的接口版本是 <code>{hub}</code>，这个 GUI 用的是 <code>{gui}</code>。为免读错或写坏数据，GUI 不会连接这个 hub。
      </p>
      <p>请把 hub 和 GUI 更新到同一版本，再重启 hub（<code>crossagents hub start</code>）。hub 重启后这里会自动重新连接。</p>
    </div>
  );
}

export function App() {
  useSystemNotices();
  const { route, direction, key: transitionKey } = useRouteTransition();
  const [section, a, b, c] = route;
  const { state, focus, peek } = useLayout();
  const { layout } = usePlatform();
  const narrow = layout === "narrow";
  const wide = layout === "wide";

  const sidebar = useSidebar();
  const bottomHeight = useBottomHeight();

  // A work group's tool column follows its Leader and the routed (or latest) round.
  const workRoute = section === "work" ? a : undefined;
  const workInfo = useHubData(
    () => (workRoute ? api.getWork(workRoute) : Promise.resolve(null)),
    [workRoute],
    (e) => e.type.startsWith("run.") || e.type.startsWith("work."),
  );
  const workHere = workRoute && workInfo.data?.work.id === workRoute ? workInfo.data : undefined;
  const workRun = b ?? workHere?.runs.slice().sort((x, y) => x.created_at.localeCompare(y.created_at)).pop()?.id;

  // `#/work/<id>/<round>/graph` (a link the person can be sent; the mock previews too) opens 提交图.
  const graphRoute = section === "work" && c === "graph" ? a : undefined;
  useEffect(() => {
    if (graphRoute) openTool("graph");
  }, [graphRoute]);
  // `#/work/<id>/<round>/<task>` shows the 任务 tab; leaving the route puts the right dock back.
  const routeTask = section === "work" && a && c && c !== "graph" && c !== "delete" ? c : undefined;
  useEffect(() => {
    if (routeTask) routeTool("task");
  }, [routeTask]);
  const mismatch = useVersionMismatch();
  // The person stopped the local hub, or it died: say so and offer the way back, instead of
  // spinning or starting it behind their back. Settings → Hub stays reachable (its logs).
  const hub = useHubControl();
  const hubDown = hub.local && hub.status?.running === false && !(route[0] === "settings" && route[1] === "hub");

  // Pages the hub does not have, and pages whose request it refused, have no entry points;
  // a link to one lands on the list (app/routes.ts).
  const git = useFeatureSupport("git");
  const work = useFeatureSupport("work");
  const has = (f: { known: boolean; show: boolean; disabled: boolean }) => !(f.known && (!f.show || f.disabled));
  const redirect = redirectOf(route, { git: has(git), work: has(work) });
  useEffect(() => {
    if (redirect) replaceNavigate(...redirect);
  }, [redirect?.join("/")]);

  const { hosts, activeHostId } = useHosts();
  const hostsRef = useRef({ hosts, activeHostId });
  hostsRef.current = { hosts, activeHostId };
  const trackedHostRouteRef = useRef<{ hostId: string; hash: string }>({
    hostId: activeHostId,
    hash: window.location.hash || "#/",
  });

  useEffect(() => {
    const onHash = () => {
      const hostId = pendingHostSwitchTarget() ?? hostsRef.current.activeHostId;
      const nextHash = window.location.hash || "#/";
      trackedHostRouteRef.current = { hostId, hash: nextHash };
      saveHostRoute(hostId, nextHash);
    };
    window.addEventListener("hashchange", onHash);
    return () => window.removeEventListener("hashchange", onHash);
  }, []);

  useEffect(() => {
    const currentHash = window.location.hash || "#/";
    const prev = trackedHostRouteRef.current;
    if (prev.hostId && prev.hostId !== activeHostId) {
      saveHostRoute(prev.hostId, prev.hash);
      const handled = consumeProgrammaticHostSwitch(activeHostId);
      if (!handled && isHostScopedRoute(currentHash)) {
        const dest = getSavedHostRoute(activeHostId) ?? "#/";
        if (window.location.hash !== dest) window.location.replace(dest);
      }
    }
    const nextHash = window.location.hash || "#/";
    trackedHostRouteRef.current = { hostId: activeHostId, hash: nextHash };
    saveHostRoute(activeHostId, nextHash);
  }, [activeHostId]);

  const shows = useTabShows();
  const docks = state.docks;
  const bottomShows = docks.bottom.open && docks.bottom.tabs.some(shows);
  const bottomTab = shownTab({ ...docks.bottom, tabs: docks.bottom.tabs.filter(shows) });
  const terminalKey = useRef(() => {});
  terminalKey.current = () => toggleTerminal(bottomTab ?? null, bottomShows);

  // Ctrl+N (Cmd+N): new chat; Ctrl+B: toggle conversation list; Ctrl+I: the info rail;
  // Ctrl+`: the terminal; Ctrl+K: search; Cmd/Ctrl+1..9: switch hosts; Alt+←/→: history.
  const listShownRef = useRef(true);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const hostIdx = hostIndexFromShortcut(e);
      if (hostIdx !== null) {
        const { hosts: list } = hostsRef.current;
        if (list.length >= 2 && hostIdx < list.length) {
          e.preventDefault();
          void switchHostWithRoute(list[hostIdx].id);
          return;
        }
      }
      const mod = (e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey;
      if (mod && e.key === "`") {
        e.preventDefault();
        terminalKey.current();
      } else if (mod && e.key.toLowerCase() === "n") {
        e.preventDefault();
        startNew("chat");
      } else if (mod && e.key === ",") {
        e.preventDefault();
        window.location.hash = "/settings";
      } else if (mod && e.key.toLowerCase() === "k") {
        e.preventDefault();
        if (!listShownRef.current) toggleSidebar();
        if (!document.querySelector("[data-conv-search] input") || listCovered()) navigate();
        requestConvSearch();
      } else if (e.key === "F11") {
        e.preventDefault();
        getBridge()?.command?.("fullscreen");
      } else if (mod && e.key.toLowerCase() === "b") {
        e.preventDefault();
        toggleSidebar();
      } else if (mod && e.key.toLowerCase() === "i") {
        e.preventDefault();
        toggleRail();
      } else if (e.altKey && !e.ctrlKey && (e.key === "ArrowLeft" || e.key === "ArrowRight")) {
        e.preventDefault();
        if (e.key === "ArrowLeft") history.back();
        else history.forward();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  let main: ReactNode;
  /** What the tabs follow here; pages with neither conversation nor run have no docks. */
  let tools: Pick<Parameters<typeof ToolColumn>[0], "follow" | "task" | "run" | "onClose" | "onCloseTask"> | null = null;
  switch (redirect ? "" : section) {
    case "new":
      main = <HomeView />;
      break;
    // An old `#/runs/<id>` link: it goes to the conversation the run belongs to.
    case "runs":
      main = a ? <RunRedirect runId={a} tail={route.slice(2)} /> : <HomeView />;
      break;
    case "s":
      main = a ? (
        <Sessions primary={a} question={b === "questions" ? c : undefined} messageId={b === "m" ? c : undefined} segment={b === "segment" ? c : undefined} mobileShell={narrow} />
      ) : (
        <HomeView />
      );
      if (a) tools = { follow: focusedOf(a, state.beside, focus), onClose: closeTools };
      break;
    // 一个工作组：主导的对话连续不断，各轮是其中的分隔。
    case "work":
      main = a ? <WorkView key={a} workId={a} roundId={b} selectedTask={routeTask} confirmDelete={c === "delete"} /> : <HomeView />;
      if (a && routeTask && workRun)
        tools = {
          task: { run: workRun, task: routeTask },
          follow: workHere?.work.lead,
          run: workRun,
          onClose: () => {
            closeTools();
            replaceNavigate("work", a, ...(b ? [b] : []));
          },
          onCloseTask: () => replaceNavigate("work", a, ...(b ? [b] : [])),
        };
      else if (a) tools = { follow: workHere?.work.lead, run: workRun, onClose: closeTools };
      break;
    case "settings":
      main = <SettingsView page={a} rest={route.slice(2)} />;
      break;
    default:
      main = <HomeView />;
  }

  const { right, bottom } = docks;
  // The route's task opens the right dock while the route lasts, unless its tab went below.
  const taskOnRight = !!routeTask && right.tabs.includes("task");
  // Beside the conversation (wide) the panel needs a tab to show; covering it, it opens regardless.
  const panelOpen = !!tools && (wide ? (right.open || taskOnRight) && right.tabs.some(shows) : right.open || peek || taskOnRight);
  const below = wide && !!tools && bottom.open && bottom.tabs.some(shows);

  // Ctrl+B folds the list on the wide and medium layouts; the narrow one has it as its root page.
  const listHidden = !narrow && !sidebar.docked;
  listShownRef.current = !listHidden;
  const screen = screenOf(route);
  const detail = showsDetail(route);
  const shellHeader = narrow ? needsShellHeader(route) : null;

  const mainCol = (
    <div className="ca-main-col">
      {/* The same header as every page pushed on the list: the back icon, then the page's name. */}
      {shellHeader && (
        <div className="topbar ca-pg-phhead">
          <NarrowBackButton onClick={() => stepBack(route)} />
          <h1 className="title">{shellHeader.title}</h1>
        </div>
      )}
      <main className="main">
        {hubDown ? (
          <HubDown stopped={hub.status?.manually_stopped === true} busy={hub.busy === "start"} error={hub.error} onStart={() => void startHub()} />
        ) : mismatch ? (
          <VersionMismatchView {...mismatch} />
        ) : (
          main
        )}
      </main>
      {below && tools && (
        <>
          <div
            className="row-edge"
            role="separator"
            aria-orientation="horizontal"
            title="拖动调整高度，双击还原，拖到底收起"
            onPointerDown={(e) => dragBottom(e, bottomHeight, { below: COLLAPSE.bottom, close: closeBottom, hint: "collapse-bottom" })}
            onDoubleClick={() => setBottomHeight(BOTTOM.initial)}
          />
          <section className="bottom-dock" style={{ height: bottomHeight }}>
            <ToolColumn dock="bottom" {...tools} />
          </section>
        </>
      )}
    </div>
  );

  const app = (
    <AppShell
      screen={screen}
      listHidden={listHidden}
      panelOpen={panelOpen}
      onClosePanel={closeTools}
      detail={detail}
      direction={direction}
      transitionKey={transitionKey}
      pageKey={`${section ?? ""}-${a ?? ""}`}
      onBack={() => stepBack(route)}
      banners={
        <>
          <ConnectionBanner />
          <HubStaleBanner />
          <FreshStartBanner />
          <UpdateBanner />
        </>
      }
      list={
        <div className="ca-master">
          <ConversationListPage />
        </div>
      }
      main={mainCol}
      panel={
        panelOpen && tools ? (
          <div className="drawer">
            <ToolColumn dock="right" {...tools} />
          </div>
        ) : null
      }
    >
      <FileViewerHost />
      <TabDragLayer />
      <TerminalHydrate />
      <BrowserHost />
      {tools && <TerminalScope follow={tools.follow} run={tools.run} />}
      <TerminalProblem />
    </AppShell>
  );
  if (!inDesktop) return app;
  return (
    <div className="window">
      <Titlebar />
      {app}
      <TitleTipLayer />
    </div>
  );
}
