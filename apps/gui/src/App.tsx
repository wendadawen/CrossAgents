import { useEffect, useRef, useState, type PointerEvent as ReactPointerEvent, type ReactNode } from "react";
import { api, getBridge } from "./api";
import { useHubData, useSharedHubResource, useVersionMismatch, type VersionMismatch } from "./hub";
import { closeBeside, closeBottom, closeTools, focusSession, focusedOf, openTool, routeTool, setRatio, useLayout, usePanes } from "./panes";
import { shownTab } from "./lib/docks";
import { FileViewerHost } from "./FileViewer";
import { TabDragLayer } from "./tabs";
import { TerminalHydrate, TerminalProblem, TerminalScope, toggleTerminal, useTabShows } from "./terminal";
import { BrowserHost } from "./browser";
import { startNew } from "./menubar";
import { toggleRail } from "./rail";
import { useSystemNotices } from "./notify";
import { buildHash, isToolRoot } from "./lib/routes";
import { navigate, replaceNavigate, stepBack, useRouteTransition } from "./router";
import { ConversationListPane } from "./shell/ConversationListPane";
import { NarrowBackButton } from "./shell/BackButton";
import { Titlebar, inDesktop, toggleSidebar, useSidebar } from "./titlebar";
import { ToolColumn } from "./ToolColumn";
import { BOTTOM, COLLAPSE, dragBottom, setBottomHeight, useBottomHeight } from "./lib/widths";
import { HomeView } from "./views/Home";
import { RunView } from "./views/Run";
import { SessionView } from "./views/Session";
import { SettingsView } from "./views/Settings";
import { NodesView } from "./views/NodesView";
import { UsageView } from "./views/Usage";
import { ToolTabs } from "./views/ToolTabs";
import { ExpertiseView } from "./views/Expertise";
import { LessonsView } from "./views/Lessons/Lessons";
import { WorkspaceView } from "./views/Workspace";
import { WorkView } from "./views/Work";
import { GitView } from "./views/Git";
import { ExtensionDetail } from "./extensions/page/Detail";
import { ExtensionsView } from "./extensions/page/Extensions";
import { ExtensionPageView } from "./extensions/page/Host";
import { useFeatureSupport } from "./lib/features";
import { TitleTipLayer } from "./TitleTip";
import { listCovered, requestConvSearch } from "./lib/convSearch";
import { usePlatform } from "./platform";
import { AppShell } from "./app/AppShell";
import { ConnectionBanner, UpdateBanner } from "./app/BannersPage";
import { ListFoot } from "./app/ListFoot";
import { needsShellHeader, redirectOf, screenOf, showsDetail } from "./app/routes";

export { navigate };

/** Runs shown in the sidebar, newest first. */
const SIDEBAR_RUNS = 12;
/** Runs whose sessions stay listed under them; finished runs fold theirs away. */
export const ACTIVE_RUN = ["planning", "awaiting_approval", "running", "paused"];

/** Recent runs with their tasks, for grouping sessions by run. */
export function useRunTree() {
  return useSharedHubResource(
    "runTree",
    async () => {
      const { runs } = await api.listRuns();
      const recent = runs.slice().sort((a, b) => b.created_at.localeCompare(a.created_at)).slice(0, SIDEBAR_RUNS);
      return Promise.all(recent.map((r) => api.getRun(r.id)));
    },
    (e) => e.type.startsWith("run.") || e.type === "task.status_changed" || e.type === "task.handed_off",
    { pinned: true },
  );
}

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
function Sessions({ primary, question, messageId, mobileShell }: { primary: string; question?: string; messageId?: string; mobileShell: boolean }) {
  const { beside, ratio } = usePanes();
  const { focus } = useLayout();
  const ref = useRef<HTMLDivElement>(null);
  const [doomed, setDoomed] = useState<"primary" | "beside" | null>(null);
  useEffect(() => { if (question || messageId) focusSession(primary); }, [primary, question, messageId]);
  if (mobileShell || !beside || beside === primary) return <SessionView key={primary} name={primary} questionId={question} focusMessageId={messageId} />;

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
      <div className={`split-session split-primary ${doomed === "primary" ? "doomed" : ""}`}><SessionView key={primary} name={primary} questionId={question} focusMessageId={messageId} onClosePane={closePrimary} /><button className="split-switch" onClick={() => focusSession(beside)}>切换到另一会话</button></div>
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

  // A run's page follows its Leader too (the planner).
  const runRoute = section === "runs" ? a : undefined;
  const runInfo = useHubData(
    () => (runRoute ? api.getRun(runRoute) : Promise.resolve(null)),
    [runRoute],
    (e) => e.type.startsWith("run."),
  );
  const runLead = runRoute && runInfo.data?.run.id === runRoute ? runInfo.data.run.planner : undefined;

  // `#/runs/<id>/graph` (a link the person can be sent; the mock previews too) opens 提交图.
  const graphRoute = section === "runs" && b === "graph" ? a : undefined;
  useEffect(() => {
    if (graphRoute) openTool("graph");
  }, [graphRoute]);
  // `#/runs/<id>/tasks/<task>` shows the 任务 tab; leaving the route puts the right dock back.
  const routeTask = section === "runs" && a && b === "tasks" ? c : undefined;
  useEffect(() => {
    if (routeTask) routeTool("task");
  }, [routeTask]);
  const mismatch = useVersionMismatch();

  // Pages an older hub does not have, and pages whose request it refused, have no entry points;
  // an old link to one (or to #/todos) lands on the list (app/routes.ts).
  const git = useFeatureSupport("git");
  const lessons = useFeatureSupport("lessons");
  const work = useFeatureSupport("work");
  const has = (f: { known: boolean; show: boolean; disabled: boolean }) => !(f.known && (!f.show || f.disabled));
  const redirect = redirectOf(route, { git: has(git), lessons: has(lessons), work: has(work) });
  useEffect(() => {
    if (redirect) replaceNavigate(...redirect);
  }, [redirect?.join("/")]);

  const shows = useTabShows();
  const docks = state.docks;
  const bottomShows = docks.bottom.open && docks.bottom.tabs.some(shows);
  const bottomTab = shownTab({ ...docks.bottom, tabs: docks.bottom.tabs.filter(shows) });
  const terminalKey = useRef(() => {});
  terminalKey.current = () => toggleTerminal(bottomTab ?? null, bottomShows);

  // Ctrl+N (Cmd+N): new chat; Ctrl+B: toggle conversation list; Ctrl+I: the info rail;
  // Ctrl+`: the terminal; Ctrl+K: search; Alt+←/→: history.
  const listShownRef = useRef(true);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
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
        if (!document.querySelector(".ca-conv-search-box input") || listCovered()) navigate();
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
    case "nodes":
      main = <NodesView git={git} lessons={lessons} />;
      break;
    case "new":
      main = <HomeView />;
      break;
    case "runs":
      main = a ? <RunView runId={a} selectedTask={b === "tasks" ? c : undefined} confirmDelete={b === "delete"} /> : <HomeView />;
      if (a && routeTask)
        tools = {
          task: { run: a, task: routeTask },
          follow: runLead,
          run: a,
          onClose: () => {
            closeTools();
            replaceNavigate("runs", a);
          },
          onCloseTask: () => replaceNavigate("runs", a),
        };
      else if (a) tools = { follow: runLead, run: a, onClose: closeTools };
      break;
    case "s":
      main = a ? (
        <Sessions primary={a} question={b === "questions" ? c : undefined} messageId={b === "m" ? c : undefined} mobileShell={narrow} />
      ) : (
        <HomeView />
      );
      if (a) tools = { follow: focusedOf(a, state.beside, focus), onClose: closeTools };
      break;
    case "w":
      main = a ? <WorkspaceView key={a} wsKey={a} /> : <HomeView />;
      break;
    // 一个工作组：主导的对话连续不断，各轮是其中的分隔（docs/tasks/G1.md §3.5）。
    case "work":
      main = a ? <WorkView key={a} workId={a} roundId={b} /> : <HomeView />;
      if (a) tools = { follow: workHere?.work.lead, run: workRun, onClose: closeTools };
      break;
    case "agents":
      // Legacy #/agents links now route to 设置 → AI 服务.
      main = <SettingsView page="services" />;
      break;
    case "usage":
      main = <UsageView />;
      break;
    case "expertise":
      main = <ExpertiseView />;
      break;
    case "lessons":
      main = <LessonsView />;
      break;
    case "settings":
      main = <SettingsView page={a} />;
      break;
    // 扩展: the list, one extension's approval screen, and pages an extension registered.
    case "extensions":
      main = a ? <ExtensionDetail name={a} /> : <ExtensionsView />;
      break;
    case "ext":
      main = a && b ? <ExtensionPageView extension={a} id={b} /> : <ExtensionsView />;
      break;
    case "git":
      main = <GitView path={a} />;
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
      {/* The same header as every page pushed on the list: the back icon, then the page's name
          (docs/design/v4 §6.1). */}
      {shellHeader && (
        <div className="topbar ca-pg-phhead">
          <NarrowBackButton onClick={() => stepBack(route)} />
          <h1 className="title">{shellHeader.title}</h1>
        </div>
      )}
      <main className="main">
        {!mismatch && isToolRoot(route) && <ToolTabs section={section} />}
        {mismatch ? <VersionMismatchView {...mismatch} /> : main}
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
          <UpdateBanner />
        </>
      }
      list={
        <>
          <div className="ca-master">
            <ConversationListPane />
          </div>
          <ListFoot current={section === "settings"} />
        </>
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
