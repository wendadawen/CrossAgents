import { useEffect, useRef, useState, type ReactNode } from "react";
import { api, errorText } from "./api";
import { useHubData } from "./hub";
import { useVersionMismatch, type VersionMismatch } from "./hubEvents";
import { closeBottom, closeTools, openTool, routeTool, useLayout } from "./panes";
import { shownTab } from "./lib/docks";
import { TerminalProblem, TerminalScope, toggleTerminal, useTabShows } from "./terminal";
import { startNew } from "./menubar";
import { toggleRail } from "./rail";
import { useSystemNotices } from "./notify";
import { navigate, replaceNavigate, stepBack, useRouteTransition } from "./router";
import { ConversationListPage } from "./features/conversation-list";
import { NarrowBackButton } from "./shell/BackButton";
import { toggleSidebar, useSidebar } from "./sidebarState";
import { Titlebar, inDesktop } from "./titlebar";
import { ToolColumn } from "./ToolColumn";
import { BOTTOM, COLLAPSE, dragBottom, setBottomHeight, useBottomHeight } from "./lib/widths";
import { HomeView } from "./features/home";
import { SessionView } from "./features/session";
import { SettingsView } from "./views/Settings";
import { WorkView } from "./views/Work";
import { useFeatureSupport } from "./lib/features";
import { TitleTipLayer } from "./TitleTip";
import { listCovered, requestConvSearch } from "./lib/convSearch";
import { usePlatform } from "./platform";
import { AppHosts } from "./app/AppHosts";
import { AppShell } from "./app/AppShell";
import { ConnectionBanner, FreshStartBanner, UpdateBanner } from "./app/BannersPage";
import { needsShellHeader, redirectOf, screenOf, showsDetail } from "./app/routes";
import {
  AddHostModal,
  HostRail,
  HostRailExpandButton,
  hostIndexFromShortcut,
  switchHostWithRoute,
  useHostRouteSync,
  useHosts,
} from "./features/hosts";

/** In place of every page while the hub speaks another API version: nothing else is safe to show. */
function VersionMismatchView({ hub, gui }: VersionMismatch) {
  const localHub = window.crossagents?.localHub;
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();

  const restartLocalHub = async () => {
    if (!localHub || busy) return;
    setBusy(true);
    setError(undefined);
    try {
      await localHub.restart();
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="version-mismatch" role="alert">
      <h2>Hub 与客户端版本不匹配</h2>
      <p>
        当前 Hub 接口版本为 <code>{hub}</code>，本客户端要求 <code>{gui}</code>。为避免数据读写异常，客户端已暂停连接。
      </p>
      {localHub ? (
        <>
          <p style={{ marginTop: 14 }}>
            <button type="button" className="primary" disabled={busy} onClick={() => void restartLocalHub()}>
              {busy ? "正在重启并升级本机 Hub…" : "重启并升级本机 Hub"}
            </button>
          </p>
          {error && (
            <p className="error-bar" style={{ marginTop: 10 }}>
              {error}
            </p>
          )}
          <p style={{ color: "var(--muted)", fontSize: 12.5 }}>
            若当前连接的是远程主机，请在该主机升级并重启 Hub（<code>crossagents hub start</code>），完成后这里会自动重连。
          </p>
        </>
      ) : (
        <p>请将目标主机的 Hub 与本客户端更新到同一版本并重启 Hub（<code>crossagents hub start</code>），完成后这里会自动重连。</p>
      )}
    </div>
  );
}

export function App() {
  useSystemNotices();
  const { route, direction, key: transitionKey } = useRouteTransition();
  const [section, a, b, c] = route;
  const { state, peek } = useLayout();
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

  // Pages the hub does not have, and pages whose request it refused, have no entry points;
  // a link to one lands on the list (app/routes.ts).
  const work = useFeatureSupport("work");
  const has = (f: { known: boolean; show: boolean; disabled: boolean }) => !(f.known && (!f.show || f.disabled));
  const redirect = redirectOf(route, { work: has(work) });
  useEffect(() => {
    if (redirect) replaceNavigate(...redirect);
  }, [redirect?.join("/")]);

  const { hosts, activeHostId } = useHosts();
  const hostsRef = useRef({ hosts, activeHostId });
  hostsRef.current = { hosts, activeHostId };
  useHostRouteSync(activeHostId);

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
        window.crossagents?.command?.("fullscreen");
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
    case "s":
      main = a ? (
        <SessionView
          key={a}
          name={a}
          questionId={b === "questions" ? c : undefined}
          focusMessageId={b === "m" ? c : undefined}
          focusSegment={b === "segment" ? c : undefined}
        />
      ) : (
        <HomeView />
      );
      if (a) tools = { follow: a, onClose: closeTools };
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
      main = <SettingsView page={a} />;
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

  const remotePairBridge = window.crossagents?.remoteClient;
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
          <FreshStartBanner />
          <UpdateBanner />
        </>
      }
      hostRail={<HostRail />}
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
      <AppHosts />
      {tools && <TerminalScope follow={tools.follow} run={tools.run} />}
      <TerminalProblem />
      <AddHostModal
        onPairRecord={remotePairBridge ? (record) => remotePairBridge.pairWithRecord(record) : undefined}
      />
    </AppShell>
  );
  if (!inDesktop) return app;
  return (
    <div className="window">
      <Titlebar hostRailExpand={<HostRailExpandButton forceShow />} />
      {app}
      <TitleTipLayer />
    </div>
  );
}
