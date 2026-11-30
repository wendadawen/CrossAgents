import {
  useEffect,
  useRef,
  useState,
  type CSSProperties,
  type PointerEvent as ReactPointerEvent,
  type ReactNode,
  type TouchEvent as ReactTouchEvent,
} from "react";
import { Cpu, Gauge, Inbox, MessageCircle, Settings as SettingsIcon, Wrench } from "lucide-react";
import { api, getBridge } from "./api";
import { useHubData, useSharedHubResource, useVersionMismatch, type VersionMismatch } from "./hub";
import { closeBeside, closeBottom, closeTools, focusSession, focusedOf, openTool, routeTool, setRatio, useLayout, usePanes } from "./panes";
import { shownTab } from "./lib/docks";
import { FileViewerHost } from "./FileViewer";
import { TabDragLayer } from "./tabs";
import { TerminalHydrate, TerminalProblem, TerminalScope, toggleTerminal, useTabShows } from "./terminal";
import { BrowserHost } from "./browser";
import { BrandMark, sessionLabel, useAgents } from "./components";
import { browserSession, chatsReturnTarget, recalledChatRoute, rememberChatRoute } from "./lib/chatReturn";
import { startNew } from "./menubar";
import { toggleRail } from "./rail";
import { useSystemNotices } from "./notify";
import { useQuestions } from "./questions";
import { todoItems } from "./lib/todos";
import { useIsNarrow } from "./lib/layout";
import { hasActiveBackOverlay } from "./lib/backStack";
import { activeRootTab, buildHash, isDetailRoute, isToolRoot, type RootTab } from "./lib/routes";
import { useBackHandler } from "./lib/useBackHandler";
import { useRemoteSnapshot } from "./lib/useRemoteSnapshot";
import { navigate, replaceNavigate, stepBack, useRouteTransition } from "./router";
import { ConversationListPane } from "./shell/ConversationListPane";
import { NarrowBackButton } from "./shell/BackButton";
import { GlobalConnectionBanner, GlobalUpdateBanner } from "./shell/GlobalBanners";
import { Titlebar, inDesktop, toggleSidebar, useSidebar } from "./titlebar";
import { ToolColumn, useToolsFloat } from "./ToolColumn";
import { BOTTOM, COLLAPSE, SIDEBAR, TOOLS, dragBottom, dragEdge, setBottomHeight, setSidebarWidth, setToolsWidth, useWidths } from "./lib/widths";
import { HomeView } from "./views/Home";
import { RunView } from "./views/Run";
import { SessionView } from "./views/Session";
import { SettingsView } from "./views/Settings";
import { TodosView } from "./views/TodosView";
import { NodesView } from "./views/NodesView";
import { UsageView } from "./views/Usage";
import { ToolTabs, useToolsHome } from "./views/ToolTabs";
import { ExpertiseView } from "./views/Expertise";
import { LessonsView } from "./views/Lessons/Lessons";
import { WorkspaceView } from "./views/Workspace";
import { WorkView } from "./views/Work";
import { GitView } from "./views/Git";
import { ExtensionDetail } from "./extensions/page/Detail";
import { ExtensionsView } from "./extensions/page/Extensions";
import { ExtensionPageView } from "./extensions/page/Host";
import { FEATURE_LABELS, useFeatureSupport, type FeatureSupport } from "./lib/features";
import { TitleTipLayer } from "./TitleTip";
import { listCovered, requestConvSearch } from "./lib/convSearch";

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

/** Every scrolled list or page on screen back to its top, the way a phone's tab bar does it. */
function scrollStageToTop() {
  for (const el of document.querySelectorAll<HTMLElement>(".ca-stage *")) {
    if (el.scrollTop > 0 && el.scrollHeight > el.clientHeight) el.scrollTo({ top: 0, behavior: "smooth" });
  }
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

/**
 * A page this hub does not have: an older hub that listed no features, or one that refused the
 * page's request (403) and said why (`support.reason`). The entry is hidden or greyed in the
 * sidebar; a link that still leads here gets this in place of a view that would only error.
 */
function UnavailablePage({ label, support }: { label: string; support: FeatureSupport }) {
  const why = support.reason ?? "这个 hub 是较早的版本，没有这个功能。把 hub 换成同一版本后重新连接即可。";
  // A refusal is about this credential and the hub has just said why; an old hub's reason is
  // in the version tooltip, which is where a person compares versions anyway.
  const where = support.reason
    ? "侧栏里这个入口已经变灰，悬停可以再看一次这条消息。"
    : "侧栏版本号的提示里写着原因。";
  return (
    <div className="version-mismatch" role="alert">
      <h2>{label}{support.reason ? "现在不可用" : "在这个 hub 上不可用"}</h2>
      <p>{why}</p>
      <p>
        {where}
        <a href="#/">回到首页</a>。
      </p>
    </div>
  );
}

export function App() {
  useSystemNotices();
  const { route, direction, key: transitionKey } = useRouteTransition();
  const [section, a, b, c] = route;
  const { state, focus, peek } = useLayout();

  const isNarrow = useIsNarrow();
  const sidebar = useSidebar();
  const sidebarRef = useRef(sidebar);
  sidebarRef.current = sidebar;
  const floatTools = useToolsFloat();
  const widths = useWidths(sidebar.docked);
  const rootTab = activeRootTab(route);
  const toolsHome = useToolsHome();
  const detail = isDetailRoute(route);

  // Remember the 对话 detail page being viewed, so 「对话」 can come back to it (lib/chatReturn.ts).
  useEffect(() => {
    rememberChatRoute(route, browserSession());
  }, [route]);

  const questions = useQuestions();
  const agents = useAgents();
  const runs = useRunTree();
  const remoteSnap = useRemoteSnapshot();
  const todoCount = todoItems({
    items: questions.data?.items ?? [],
    runs: runs.data ?? [],
    now: Date.now(),
  }).length;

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
  // Pages an older hub does not have, and pages whose request it refused (docs/TODO.md §二).
  const git = useFeatureSupport("git");
  const lessons = useFeatureSupport("lessons");
  const work = useFeatureSupport("work");
  /** The page itself when the hub has it; the explanation when it does not or refused it. */
  const orOff = (support: FeatureSupport, label: string, page: ReactNode) =>
    support.known && (!support.show || support.disabled) ? <UnavailablePage label={label} support={support} /> : page;

  const shows = useTabShows();
  const docks = state.docks;
  const bottomShows = docks.bottom.open && docks.bottom.tabs.some(shows);
  const bottomTab = shownTab({ ...docks.bottom, tabs: docks.bottom.tabs.filter(shows) });
  const terminalKey = useRef(() => {});
  terminalKey.current = () => toggleTerminal(bottomTab ?? null, bottomShows);

  // Ctrl+N (Cmd+N): new chat; Ctrl+B: toggle conversation list; Ctrl+I: the info rail;
  // Ctrl+`: the terminal; Ctrl+K: search; Alt+←/→: history.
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
        if (!sidebarRef.current.docked) toggleSidebar();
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
  switch (section) {
    case "todos":
      main = <TodosView />;
      break;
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
        <Sessions
          primary={a}
          question={b === "questions" ? c : undefined}
          messageId={b === "m" ? c : undefined}
          mobileShell={isNarrow}
        />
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
      main = orOff(work, FEATURE_LABELS.work, a ? <WorkView key={a} workId={a} roundId={b} /> : <HomeView />);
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
      main = orOff(lessons, FEATURE_LABELS.lessons, <LessonsView />);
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
      main = orOff(git, FEATURE_LABELS.git, <GitView path={a} />);
      break;
    default:
      main = <HomeView />;
  }

  const { right, bottom } = docks;
  // The route's task opens the right dock while the route lasts, unless its tab went below.
  const taskOnRight = !!routeTask && right.tabs.includes("task");
  const drawer = !!tools && (floatTools ? right.open || peek || taskOnRight : (right.open || taskOnRight) && right.tabs.some(shows));
  const below = !isNarrow && !!tools && !floatTools && bottom.open && bottom.tabs.some(shows);
  useBackHandler(Boolean(drawer && floatTools), closeTools);

  // On a desktop, 「对话」 from another tab returns to the conversation last open here (a
  // conversation that no longer exists falls back to the home): the list stays beside it, so
  // coming back to the open conversation is coming back to the page as it was. On a phone the
  // list is the 对话 tab's own page and a conversation is a page pushed on top of it, so a tab
  // always opens its root, as every phone's tab bar does (docs/design/v4 §6.0.1 rule 5).
  const chatsHref =
    rootTab === "chats" || isNarrow
      ? "#/"
      : "#" + buildHash(...chatsReturnTarget(recalledChatRoute(browserSession()), (seg) => !agents.data || agents.data.some((ag) => ag.id === seg || sessionLabel(ag) === seg)));

  const navItems: Array<{ id: RootTab; label: string; href: string; icon: ReactNode; badge?: number }> = [
    { id: "chats", label: "对话", href: chatsHref, icon: <MessageCircle size={18} strokeWidth={1.8} /> },
    { id: "todos", label: "待办", href: "#/todos", icon: <Inbox size={18} strokeWidth={1.8} />, badge: todoCount },
    { id: "usage", label: "用量", href: "#/usage", icon: <Gauge size={18} strokeWidth={1.8} /> },
    // 「工具」 opens Git (偏好 when Git is off); 节点 is one of its tabs. The root-tab id stays "nodes".
    { id: "nodes", label: "工具", href: toolsHome, icon: <Wrench size={18} strokeWidth={1.8} /> },
    { id: "settings", label: "设置", href: "#/settings", icon: <SettingsIcon size={18} strokeWidth={1.8} /> },
  ];

  const mainCol = (
    <div className="ca-main-col">
      {/* The same header as every page pushed on a tab: the back icon, then the page's name
          (docs/design/v4 §6.1). */}
      {isNarrow && (section === "new" || (section === "ext" && Boolean(a && b))) && (
        <div className="topbar ca-pg-phhead">
          <NarrowBackButton onClick={() => stepBack(route)} />
          <h1 className="title">{section === "new" ? "新对话" : "扩展页面"}</h1>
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
            onPointerDown={(e) => dragBottom(e, widths.bottom, { below: COLLAPSE.bottom, close: closeBottom, hint: "collapse-bottom" })}
            onDoubleClick={() => setBottomHeight(BOTTOM.initial)}
          />
          <section className="bottom-dock">
            <ToolColumn dock="bottom" {...tools} />
          </section>
        </>
      )}
    </div>
  );

  const connDot =
    remoteSnap?.phase === "connected"
      ? "ok"
      : remoteSnap?.phase === "connecting"
        ? "warn"
        : remoteSnap?.phase === "revoked" || remoteSnap?.phase === "offline"
          ? "danger"
          : "";

  const swipeElRef = useRef<HTMLDivElement | null>(null);
  const swipeStateRef = useRef<{
    tracking: boolean;
    active: boolean;
    startX: number;
    startY: number;
    dx: number;
    timer: number | null;
  }>({
    tracking: false,
    active: false,
    startX: 0,
    startY: 0,
    dx: 0,
    timer: null,
  });

  useEffect(() => {
    const s = swipeStateRef.current;
    if (s.timer !== null) {
      window.clearTimeout(s.timer);
      s.timer = null;
    }
    s.tracking = false;
    s.active = false;
    s.dx = 0;
    const el = swipeElRef.current;
    if (el) {
      el.style.transform = "";
      el.style.transition = "";
    }
    return () => {
      if (s.timer !== null) {
        window.clearTimeout(s.timer);
        s.timer = null;
      }
    };
  }, [section, a]);

  const popCurrentDetail = () => {
    stepBack(route);
  };

  const onDetailTouchStart = (e: ReactTouchEvent<HTMLDivElement>) => {
    if (!isNarrow || !detail || drawer || hasActiveBackOverlay() || e.touches.length !== 1) return;
    const touch = e.touches[0];
    if (touch.clientX > 32) return;
    const target = e.target as HTMLElement | null;
    if (target?.closest("[role='dialog'], .ca-sheet, .ca-sheet-backdrop, .council-backdrop, .rail-drawer, .menu, .more-menu, .table-scroll, .ca-dir-crumbs, pre, input[type='range']")) return;
    const s = swipeStateRef.current;
    if (s.timer !== null) {
      window.clearTimeout(s.timer);
      s.timer = null;
    }
    s.tracking = true;
    s.active = false;
    s.startX = touch.clientX;
    s.startY = touch.clientY;
    s.dx = 0;
  };

  const onDetailTouchMove = (e: ReactTouchEvent<HTMLDivElement>) => {
    const s = swipeStateRef.current;
    if (!s.tracking || e.touches.length !== 1) return;
    const touch = e.touches[0];
    const dx = touch.clientX - s.startX;
    const dy = touch.clientY - s.startY;
    if (!s.active) {
      if (Math.abs(dy) > 12 && Math.abs(dy) >= Math.abs(dx)) {
        s.tracking = false;
        return;
      }
      if (dx > 10 && dx > Math.abs(dy) * 1.4) {
        s.active = true;
      } else {
        return;
      }
    }
    const clamped = Math.max(0, dx);
    s.dx = clamped;
    const el = swipeElRef.current;
    if (el) {
      el.style.transition = "none";
      el.style.transform = `translate3d(${clamped}px, 0, 0)`;
    }
  };

  const onDetailTouchEnd = () => {
    const s = swipeStateRef.current;
    if (!s.tracking) return;
    const wasActive = s.active;
    const dx = s.dx;
    s.tracking = false;
    s.active = false;
    s.dx = 0;
    const el = swipeElRef.current;
    if (!wasActive || !el) return;
    const threshold = Math.min(88, window.innerWidth * 0.25);
    if (dx >= threshold) {
      el.style.transition = "transform 150ms cubic-bezier(0.32, 0.72, 0, 1)";
      el.style.transform = "translate3d(100%, 0, 0)";
      s.timer = window.setTimeout(() => {
        s.timer = null;
        if (swipeElRef.current) {
          swipeElRef.current.style.transition = "";
          swipeElRef.current.style.transform = "";
        }
        popCurrentDetail();
      }, 135);
    } else {
      el.style.transition = "transform 220ms cubic-bezier(0.32, 0.72, 0, 1)";
      el.style.transform = "translate3d(0, 0, 0)";
      s.timer = window.setTimeout(() => {
        s.timer = null;
        if (swipeElRef.current) {
          swipeElRef.current.style.transition = "";
          swipeElRef.current.style.transform = "";
        }
      }, 220);
    }
  };

  const animClass = transitionKey > 0 && direction !== "none" ? `ca-anim-${direction}` : "";

  const app = (
    <div
      className={`ca-shell ${detail ? "ca-is-detail" : ""}`}
      style={{ "--sidebar-width": `${widths.sidebar}px`, "--tools-width": `${widths.tools}px`, "--bottom-height": `${widths.bottom}px` } as CSSProperties}
    >
      <nav className="ca-rail" aria-label="主导航">
        <button type="button" className="ca-rail-brand" onClick={() => navigate()} title="CrossAgents" aria-label="CrossAgents 首页">
          <BrandMark size={20} />
        </button>
        {navItems.map((item) => (
          <a
            key={item.id}
            href={item.href}
            className={`ca-rail-btn ${rootTab === item.id ? "active" : ""}`}
            aria-current={rootTab === item.id ? "page" : undefined}
            aria-label={item.badge ? `${item.label}，${item.badge} 项` : item.label}
            title={item.label}
          >
            {item.icon}
            {item.badge ? <span className="v3-badge">{item.badge > 99 ? "99+" : item.badge}</span> : null}
          </a>
        ))}
        <span className="ca-rail-grow" />
        <a
          href="#/settings/connection"
          className="ca-rail-conn"
          title={remoteSnap ? `远程连接：${remoteSnap.phase}` : "连接"}
          aria-label="连接设置"
        >
          {remoteSnap ? <span className={`dot ${connDot} ${remoteSnap.phase === "connecting" ? "pulse" : ""}`} /> : <Cpu size={16} strokeWidth={1.8} />}
        </a>
      </nav>

      <div className="ca-stage">
        <GlobalConnectionBanner />
        <GlobalUpdateBanner />
        <div className={`ca-content ${drawer ? (floatTools ? "drawer-float" : "with-drawer") : ""}`}>
          {rootTab === "chats" ? (
            <div className={`ca-chats-split ${!isNarrow && !sidebar.docked ? "ca-chats-collapsed" : ""}`}>
              <div
                key={isNarrow && direction === "pop" ? `master-${transitionKey}` : "master"}
                className={`ca-master ${isNarrow && direction === "pop" && transitionKey > 0 ? "ca-anim-pop" : ""}`.trim()}
              >
                <ConversationListPane />
              </div>
              {!isNarrow && sidebar.docked && (
                <div
                  className="col-edge ca-master-edge"
                  role="separator"
                  aria-orientation="vertical"
                  title="拖动调整宽度，双击还原，拖到边上收起"
                  onPointerDown={(e) => dragEdge(e, widths.sidebar, "right", setSidebarWidth, { below: COLLAPSE.sidebar, close: () => toggleSidebar(), hint: "collapse-sidebar" })}
                  onDoubleClick={() => setSidebarWidth(SIDEBAR.initial)}
                />
              )}
              <div
                ref={isNarrow && detail ? swipeElRef : undefined}
                key={`chat-${section ?? ""}-${a ?? ""}`}
                className={`ca-detail ${animClass}`.trim()}
                onTouchStart={isNarrow && detail ? onDetailTouchStart : undefined}
                onTouchMove={isNarrow && detail ? onDetailTouchMove : undefined}
                onTouchEnd={isNarrow && detail ? onDetailTouchEnd : undefined}
                onTouchCancel={isNarrow && detail ? onDetailTouchEnd : undefined}
              >
                {mainCol}
              </div>
            </div>
          ) : (
            <div
              ref={isNarrow && detail ? swipeElRef : undefined}
              key={isNarrow ? `${section ?? ""}-${a ?? ""}` : section ?? ""}
              className={`ca-route-pane ${animClass}`.trim()}
              onTouchStart={isNarrow && detail ? onDetailTouchStart : undefined}
              onTouchMove={isNarrow && detail ? onDetailTouchMove : undefined}
              onTouchEnd={isNarrow && detail ? onDetailTouchEnd : undefined}
              onTouchCancel={isNarrow && detail ? onDetailTouchEnd : undefined}
            >
              {mainCol}
            </div>
          )}
          {drawer && tools && (
            <aside className="drawer">
              <ToolColumn dock="right" {...tools} />
            </aside>
          )}
          {drawer && !floatTools && (
            <div
              className="col-edge tools-edge"
              role="separator"
              aria-orientation="vertical"
              title="拖动调整宽度，双击还原，拖到边上收起"
              onPointerDown={(e) => dragEdge(e, widths.tools, "left", (w) => setToolsWidth(w, sidebar.docked), { below: COLLAPSE.tools, close: closeTools, hint: "collapse-tools" })}
              onDoubleClick={() => setToolsWidth(TOOLS.initial, sidebar.docked)}
            />
          )}
        </div>
      </div>

      {!detail && (
        <nav className="ca-tabbar" aria-label="主导航">
          {navItems.map((item) => (
            <a
              key={item.id}
              href={item.href}
              className={`ca-tab-btn ${rootTab === item.id ? "active" : ""}`}
              aria-current={rootTab === item.id ? "page" : undefined}
              aria-label={item.badge ? `${item.label}，${item.badge} 项` : undefined}
              onClick={(e) => {
                // The tab already showing its root: a second tap goes back to the top.
                if (rootTab !== item.id || window.location.hash !== item.href) return;
                e.preventDefault();
                scrollStageToTop();
              }}
            >
              {item.icon}
              <span>{item.label}</span>
              {item.badge ? <span className="v3-badge">{item.badge > 99 ? "99+" : item.badge}</span> : null}
            </a>
          ))}
        </nav>
      )}

      <FileViewerHost />
      <TabDragLayer />
      <TerminalHydrate />
      <BrowserHost />
      {tools && <TerminalScope follow={tools.follow} run={tools.run} />}
      <TerminalProblem />
    </div>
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

