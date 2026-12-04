// The window's title bar, drawn by the page: back/forward and the sidebar toggle; the strip
// drags the window. Page and tool-column headers stay the first row of their own panels.
// The window buttons are the system's (macOS traffic lights inset on the left, custom controls on
// the right elsewhere), so the strip leaves room for them.

import { dismissTopOverlay } from "../lib/backStack";
import { useEffect, useState, type ReactNode } from "react";
import { Icon } from "../ui/Marks";
import { connectionPill, type Tone } from "../lib/connection";
import { useConnectionState } from "../lib/useConnection";
import { useRemoteSnapshot } from "../lib/useRemoteSnapshot";
import { isMac, shortcut, shortcutPlatform } from "../lib/shortcuts";
import { navigate } from "../state/router";
import { toggleSidebar, useSidebarHidden } from "../state/sidebarState";
import { Dot } from "../ui/Dot";
import type { Status } from "../ui/Status";
import { isTauriDesktop, windowCommand } from "../platform/capabilities";
import styles from "./titlebar.module.css";

const TONE_DOT: Record<Tone, Status> = { ok: "ok", warn: "wait", danger: "bad", muted: "idle" };

/** Only the desktop app has a window to draw a title bar for. */
export const inTauri = isTauriDesktop();
export const inDesktop =
  typeof window !== "undefined" &&
  (inTauri || (__MOCK__ && new URLSearchParams(location.search).has("titlebar")));

/** Whether the page can go back / forward (Chromium's Navigation API; enabled without it). */
function useHistoryState() {
  const nav = (window as { navigation?: { canGoBack: boolean; canGoForward: boolean; addEventListener: (t: string, f: () => void) => void; removeEventListener: (t: string, f: () => void) => void } }).navigation;
  const read = () => ({ back: nav ? nav.canGoBack : true, forward: nav ? nav.canGoForward : true });
  const [state, setState] = useState(read);
  useEffect(() => {
    const update = () => setState(read());
    window.addEventListener("hashchange", update);
    nav?.addEventListener("currententrychange", update);
    return () => {
      window.removeEventListener("hashchange", update);
      nav?.removeEventListener("currententrychange", update);
    };
  }, []);
  return state;
}

export function Titlebar({ title, hostRailExpand }: { title?: string; hostRailExpand?: ReactNode }) {
  const sidebarHidden = useSidebarHidden();
  const connPill = connectionPill(useConnectionState(), useRemoteSnapshot());
  const { back, forward } = useHistoryState();
  const [focused, setFocused] = useState(() => document.hasFocus());
  useEffect(() => {
    const on = () => setFocused(true);
    const off = () => setFocused(false);
    window.addEventListener("focus", on);
    window.addEventListener("blur", off);
    return () => {
      window.removeEventListener("focus", on);
      window.removeEventListener("blur", off);
    };
  }, []);

  const onBarMouseDown = (event: React.MouseEvent<HTMLElement>) => {
    if (!inTauri || event.button !== 0) return;
    if ((event.target as Element).closest("button, a, input, [role='menu'], [role='menuitem']")) return;
    windowCommand("drag");
  };
  const onBarDoubleClick = (event: React.MouseEvent<HTMLElement>) => {
    if (!inTauri) return;
    if ((event.target as Element).closest("button, a, input, [role='menu'], [role='menuitem']")) return;
    windowCommand("maximize");
  };

  return (
    <header
      className={`${styles.titlebar} ${isMac ? styles.mac : ""} ${focused ? "" : styles.blurred}`}
      onMouseDown={onBarMouseDown}
      onDoubleClick={onBarDoubleClick}
    >
      <div className={styles.titlebarNav}>
        {sidebarHidden && hostRailExpand}
        <button className={`${styles.tbBtn} ${sidebarHidden ? "" : styles.on}`} onClick={toggleSidebar} title={`${sidebarHidden ? "显示" : "隐藏"}侧栏（${shortcut(shortcutPlatform, "Ctrl+B")}）`} aria-label="切换侧栏" aria-pressed={!sidebarHidden}>
          <Icon name="sidebar" size={16} />
        </button>
        <button className={styles.tbBtn} onClick={() => { if (!dismissTopOverlay()) history.back(); }} disabled={!back} title="后退（Alt+←）" aria-label="后退">
          <Icon name="back" size={16} />
        </button>
        <button className={styles.tbBtn} onClick={() => history.forward()} disabled={!forward} title="前进（Alt+→）" aria-label="前进">
          <Icon name="forward" size={16} />
        </button>
      </div>
      {sidebarHidden && (
        <button
          type="button"
          className={`${styles.connPill} ${styles[connPill.tone]}`}
          onClick={() => navigate("settings", "hosts")}
          title={connPill.title}
          aria-label={`连接状态：${connPill.label}，点击打开连接设置`}
        >
          <Dot status={TONE_DOT[connPill.tone]} label={connPill.label} />
          <span>{connPill.label}</span>
        </button>
      )}
      {title && <div className={styles.titlebarTitle}>{title}</div>}
      {inTauri && !isMac && (
        <div className={styles.titlebarControls}>
          <button type="button" className={styles.titlebarWinBtn} onClick={() => windowCommand("minimize")} title="最小化" aria-label="最小化">
            <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true"><path d="M1 5h8" stroke="currentColor" strokeWidth="1.2" /></svg>
          </button>
          <button type="button" className={styles.titlebarWinBtn} onClick={() => windowCommand("maximize")} title="最大化" aria-label="最大化">
            <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true"><rect x="1.5" y="1.5" width="7" height="7" fill="none" stroke="currentColor" strokeWidth="1.1" /></svg>
          </button>
          <button type="button" className={`${styles.titlebarWinBtn} ${styles.close}`} onClick={() => windowCommand("close")} title="关闭" aria-label="关闭">
            <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true"><path d="M1.5 1.5l7 7M8.5 1.5l-7 7" stroke="currentColor" strokeWidth="1.2" /></svg>
          </button>
        </div>
      )}
    </header>
  );
}
