import { useEffect, useState } from "react";
import { ArrowLeft, Bell, Download, Home, Menu, PanelRight, Plus, RefreshCw, Settings } from "lucide-react";
import type { RemoteClientSnapshot } from "./bridge";
import { agentName, useAgents } from "./components";
import { useConnectionStatus } from "./hub";
import { useUpdateState } from "./lib/updates";
import { useQuestions } from "./questions";
import { formatApkSize } from "./remote/androidUpdater";
import { toggleSidebar } from "./titlebar";
import { selectWorkspace } from "./workspace";
import { navigate, stepBack } from "./router";

function routeTitle(route: string[], agents: ReturnType<typeof useAgents>["data"]): string {
  const [section, a] = route;
  switch (section) {
    case "s":
      return a ? agentName(agents, a) : "会话";
    case "w":
      return "工作区";
    case "work":
      return "工作组";
    case "runs":
      return "协作任务";
    case "usage":
      return "用量与配额";
    case "expertise":
      return "个人偏好";
    case "lessons":
      return "排障经验";
    case "git":
      return "Git 仓库";
    case "settings":
    case "agents":
      return "设置";
    case "extensions":
    case "ext":
      return "扩展";
    default:
      return "CrossAgents";
  }
}

export function MobileTopbar({
  route,
  hasTools,
  toolsOpen,
  onToggleTools,
}: {
  route: string[];
  hasTools: boolean;
  toolsOpen: boolean;
  onToggleTools: () => void;
}) {
  const agents = useAgents();
  const status = useConnectionStatus();
  const remoteClient = window.crossagents?.remoteClient;
  const [snap, setSnap] = useState<RemoteClientSnapshot | undefined>(() => remoteClient?.getSnapshot());

  useEffect(() => {
    if (!remoteClient) return;
    setSnap(remoteClient.getSnapshot());
    return remoteClient.onSnapshot(setSnap);
  }, [remoteClient]);

  const title = routeTitle(route, agents.data);
  const canBack = route.length > 0;
  const tone = status === "connected" ? "ok" : status === "connecting" ? "warn" : "danger";

  const statusBadge = (() => {
    if (status !== "connected") {
      return status === "connecting" ? "连接中" : "离线";
    }
    if (snap?.linkStatus?.kind === "p2p") return "P2P";
    if (snap?.pairing?.mode === "direct") return "直连";
    if (snap?.linkStatus?.kind === "relay") return "中继";
    return "在线";
  })();

  return (
    <header className="mobile-topbar">
      <div className="mobile-topbar-left">
        <button
          type="button"
          className="mobile-tb-btn"
          onClick={toggleSidebar}
          aria-label="打开导航菜单"
        >
          <Menu size={18} />
        </button>
        {canBack && (
          <button
            type="button"
            className="mobile-tb-btn"
            onClick={() => stepBack(route)}
            aria-label="返回"
          >
            <ArrowLeft size={18} />
          </button>
        )}
      </div>

      <div className="mobile-topbar-center">
        <div className="mobile-topbar-title">{title}</div>
      </div>

      <div className="mobile-topbar-right">
        <a
          className={`mobile-conn-pill ${tone}`}
          href="#/settings/connection"
          title={status}
        >
          <span className={`dot ${tone} ${status === "connecting" ? "pulse" : ""}`} />
          <span>{statusBadge}</span>
        </a>
        {hasTools && (
          <button
            type="button"
            className={`mobile-tb-btn ${toolsOpen ? "on" : ""}`}
            onClick={onToggleTools}
            aria-label={toolsOpen ? "收起工具面板" : "打开工具面板"}
            aria-pressed={toolsOpen}
          >
            <PanelRight size={18} />
          </button>
        )}
        <button
          type="button"
          className="mobile-tb-btn"
          onClick={() => {
            selectWorkspace("");
            navigate();
          }}
          aria-label="新建会话"
        >
          <Plus size={18} />
        </button>
      </div>
    </header>
  );
}

export function RemoteStatusBanner() {
  const remoteClient = window.crossagents?.remoteClient;
  const [snap, setSnap] = useState<RemoteClientSnapshot | undefined>(() => remoteClient?.getSnapshot());

  useEffect(() => {
    if (!remoteClient) return;
    setSnap(remoteClient.getSnapshot());
    return remoteClient.onSnapshot(setSnap);
  }, [remoteClient]);

  if (!remoteClient || !snap || snap.phase === "connected" || snap.phase === "unpaired") {
    return null;
  }

  const isRevoked = snap.phase === "revoked";
  const isOffline = snap.phase === "offline";
  const toneClass = isRevoked ? "danger" : isOffline ? "warn" : "connecting";

  return (
    <div className={`remote-status-banner ${toneClass}`} role="status">
      <span className="remote-status-text">
        {snap.detail || (isRevoked ? "设备授权已被中心吊销" : isOffline ? "与中心连接中断" : "正在连接中心…")}
      </span>
      {isRevoked ? (
        <button
          type="button"
          className="ghost small"
          onClick={() => void window.crossagents?.connection?.forget()}
        >
          重新配对
        </button>
      ) : isOffline ? (
        <button
          type="button"
          className="ghost small"
          onClick={() => void remoteClient.reconnectNow()}
        >
          <RefreshCw size={12} />
          重连
        </button>
      ) : null}
    </div>
  );
}

export function MobileUpdateBanner() {
  const [state] = useUpdateState();
  const [dismissedVersion, setDismissedVersion] = useState<string>();
  const updates = window.crossagents?.updates;

  if (!state) return null;

  if (state.state === "available") {
    if (dismissedVersion === state.version) return null;
    const sizeText = formatApkSize(state.size);
    return (
      <div className="mobile-update-banner" role="status">
        <div className="mobile-update-row">
          <Download size={14} className="mobile-update-icon" />
          <span className="mobile-update-text">
            发现新版本 v{state.version}
            {sizeText ? `（${sizeText}）` : ""}
          </span>
          <div className="mobile-update-actions">
            <button
              type="button"
              className="ghost small"
              onClick={() => setDismissedVersion(state.version)}
            >
              稍后
            </button>
            <button
              type="button"
              className="primary small"
              onClick={() => updates?.download?.()}
            >
              立即更新
            </button>
          </div>
        </div>
      </div>
    );
  }

  if (state.state === "downloading") {
    return (
      <div className="mobile-update-banner" role="status">
        <div className="mobile-update-row">
          <Download size={14} className="mobile-update-icon" />
          <span className="mobile-update-text">
            正在下载 v{state.version}（{state.percent}%）
          </span>
        </div>
        <div className="mobile-update-progress" aria-hidden="true">
          <div className="mobile-update-fill" style={{ width: `${state.percent}%` }} />
        </div>
      </div>
    );
  }

  if (state.state === "ready") {
    if (!state.permission_needed && dismissedVersion === state.version) return null;
    return (
      <div className="mobile-update-banner" role="status">
        <div className="mobile-update-row">
          <Download size={14} className="mobile-update-icon" />
          <span className="mobile-update-text">
            {state.permission_needed
              ? "请允许安装未知来源应用，返回后自动安装"
              : `新版本 v${state.version} 已下载`}
          </span>
          <div className="mobile-update-actions">
            {!state.permission_needed && (
              <button
                type="button"
                className="ghost small"
                onClick={() => setDismissedVersion(state.version)}
              >
                稍后
              </button>
            )}
            <button
              type="button"
              className="primary small"
              onClick={() => updates?.install()}
            >
              {state.permission_needed ? "去开启" : "立即安装"}
            </button>
          </div>
        </div>
      </div>
    );
  }

  return null;
}

export function MobileBottomBar({ route }: { route: string[] }) {
  const questions = useQuestions();
  const [section] = route;
  const openItems = (questions.data?.items ?? []).filter((q) => q.status === "open");
  const openCount = openItems.length;

  // Hide on active chat / work view so keyboard & composer have full screen height.
  if (section === "s" || section === "work") {
    return null;
  }

  const isHome = !section || section === "w";
  const isSettings = section === "settings" || section === "agents";

  function openTodos() {
    const first = openItems[0];
    if (!first) {
      navigate();
      return;
    }
    if (first.kind !== "notice" && first.action === "approval" && first.run_id) {
      if (first.task_id) navigate("runs", first.run_id, "tasks", first.task_id);
      else navigate("runs", first.run_id);
      return;
    }
    navigate("s", first.from, "questions", first.id);
  }

  return (
    <nav className="mobile-bottombar" aria-label="移动端主导航">
      <button
        type="button"
        className={`mobile-tab-btn ${isHome ? "active" : ""}`}
        onClick={() => navigate()}
      >
        <Home size={19} />
        <span>首页</span>
      </button>
      <button
        type="button"
        className="mobile-tab-btn"
        onClick={toggleSidebar}
      >
        <Menu size={19} />
        <span>全部</span>
      </button>
      <button
        type="button"
        className="mobile-tab-btn"
        onClick={openTodos}
      >
        <span className="mobile-tab-icon-wrap">
          <Bell size={19} />
          {openCount > 0 && (
            <span className="mobile-tab-badge">{openCount > 99 ? "99+" : openCount}</span>
          )}
        </span>
        <span>待办</span>
      </button>
      <button
        type="button"
        className={`mobile-tab-btn ${isSettings ? "active" : ""}`}
        onClick={() => navigate("settings")}
      >
        <Settings size={19} />
        <span>设置</span>
      </button>
    </nav>
  );
}
