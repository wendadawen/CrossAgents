import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent as ReactKeyboardEvent,
} from "react";
import { createPortal } from "react-dom";
import {
  Check,
  ChevronDown,
  PanelLeftOpen,
  Pencil,
  Plus,
  RotateCw,
  Settings2,
  X,
} from "lucide-react";
import type { HostSummary } from "../../hostTypes";
import { isMac } from "../../lib/shortcuts";
import { useBackHandler } from "../../lib/useBackHandler";
import { useHosts } from "../../lib/useHosts";
import { OsIcon } from "../../osIcon";
import { usePlatform } from "../../platform";
import { navigate } from "../../router";
import { getVisualViewportBox, placeFloating, type Placement } from "../../ui/floating";
import { BrandMark } from "../../ui/Marks";
import { openAddHostModal, setHostRailCollapsed, useHostRailCollapsed } from "./hostStore";
import {
  hostShortcutLabel,
  hostStatusText,
  hostStatusTone,
  onlineHostCount,
} from "./model";
import styles from "./HostSwitcher.module.css";

/** Sidebar top active host trigger + desktop Liquid Glass popover / mobile bottom sheet. */
export function HostSwitcher() {
  const { hosts, activeHost, activeHostId, totalOtherWaiting, isMultiHost, switchHost, renameHost, reconnectHost } =
    useHosts();
  const { layout, input } = usePlatform();
  const narrow = layout === "narrow";
  const touch = input === "touch";
  const railCollapsed = useHostRailCollapsed();

  const [open, setOpen] = useState(false);
  const [place, setPlace] = useState<Placement | null>(null);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [draftAlias, setDraftAlias] = useState("");
  const [savingRename, setSavingRename] = useState(false);

  const triggerRef = useRef<HTMLButtonElement>(null);
  const panelRef = useRef<HTMLDivElement>(null);
  const renameInputRef = useRef<HTMLInputElement>(null);

  const close = useCallback((refocus = false) => {
    setOpen(false);
    setEditingId(null);
    if (refocus) triggerRef.current?.focus();
  }, []);

  useBackHandler(open, () => close(false));

  const reposition = useCallback(() => {
    if (narrow) return;
    const trigger = triggerRef.current;
    const panel = panelRef.current;
    if (!trigger || !panel) return;
    const r = trigger.getBoundingClientRect();
    const vv = getVisualViewportBox();
    if (
      r.bottom < vv.offsetTop ||
      r.top > vv.offsetTop + vv.height ||
      r.right < vv.offsetLeft ||
      r.left > vv.offsetLeft + vv.width
    ) {
      setOpen(false);
      return;
    }
    const next = placeFloating(
      { top: r.top, left: r.left, width: r.width, height: r.height },
      { width: panel.offsetWidth, height: panel.scrollHeight },
      vv,
      { align: "start", gap: 6, margin: 8 },
    );
    setPlace((old) =>
      old && old.top === next.top && old.left === next.left && old.maxWidth === next.maxWidth && old.maxHeight === next.maxHeight
        ? old
        : next,
    );
  }, [narrow]);

  useLayoutEffect(() => {
    if (!open || narrow) {
      setPlace(null);
      return;
    }
    reposition();
  }, [open, narrow, hosts.length, editingId, railCollapsed, reposition]);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.preventDefault();
      e.stopPropagation();
      if (editingId) {
        setEditingId(null);
        return;
      }
      close(true);
    };
    window.addEventListener("keydown", onKey, true);
    if (narrow) {
      return () => window.removeEventListener("keydown", onKey, true);
    }
    const away = (e: PointerEvent) => {
      const target = e.target as Node;
      if (triggerRef.current?.contains(target) || panelRef.current?.contains(target)) return;
      close(false);
    };
    const follow = (e: Event) => {
      if (e.target instanceof Node && panelRef.current?.contains(e.target)) return;
      reposition();
    };
    const vv = window.visualViewport;
    window.addEventListener("pointerdown", away);
    window.addEventListener("resize", follow);
    window.addEventListener("scroll", follow, true);
    vv?.addEventListener("resize", follow);
    vv?.addEventListener("scroll", follow);
    return () => {
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("pointerdown", away);
      window.removeEventListener("resize", follow);
      window.removeEventListener("scroll", follow, true);
      vv?.removeEventListener("resize", follow);
      vv?.removeEventListener("scroll", follow);
    };
  }, [open, narrow, editingId, close, reposition]);

  useEffect(() => {
    if (!editingId) return;
    requestAnimationFrame(() => {
      renameInputRef.current?.focus();
      renameInputRef.current?.select();
    });
  }, [editingId]);

  const startRename = (host: HostSummary) => {
    setEditingId(host.id);
    setDraftAlias(host.alias?.trim() || host.name);
  };

  const commitRename = async (host: HostSummary) => {
    if (savingRename) return;
    const trimmed = draftAlias.trim();
    if (!host.alias?.trim() && trimmed === host.name) {
      setEditingId(null);
      return;
    }
    setSavingRename(true);
    try {
      await renameHost(host.id, trimmed);
      setEditingId(null);
    } finally {
      setSavingRename(false);
    }
  };

  const handleRenameKey = (host: HostSummary, e: ReactKeyboardEvent<HTMLInputElement>) => {
    if (e.key === "Enter") {
      e.preventDefault();
      e.stopPropagation();
      void commitRename(host);
    } else if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      setEditingId(null);
    }
  };

  const selectHost = (hostId: string) => {
    close(false);
    void switchHost(hostId);
  };

  const openPairModal = () => {
    close(false);
    openAddHostModal();
  };

  const openManageHosts = () => {
    close(false);
    navigate("settings", "connection");
  };

  const activeTone = hostStatusTone(activeHost);
  const singleLocalDesktop = !isMultiHost && !narrow && (!activeHost || activeHost.kind === "local");
  const showTriggerBrand = narrow || railCollapsed || !isMultiHost;
  const onlineCount = onlineHostCount(hosts);

  const popStyle: CSSProperties = place
    ? { top: place.top, left: place.left, maxWidth: place.maxWidth, maxHeight: place.maxHeight }
    : { top: 0, left: 0, visibility: "hidden" };

  const renderHostItem = (host: HostSummary, index: number, mobile: boolean) => {
    const isActive = host.id === activeHostId;
    const tone = hostStatusTone(host);
    const statusText = hostStatusText(host);
    const shortcut = isMultiHost ? hostShortcutLabel(index, isMac) : "";
    const os = host.os ?? (host.kind === "local" ? "macos" : "other");
    const isEditing = editingId === host.id;
    const canReconnect = host.kind === "remote" && host.status === "offline";

    return (
      <div
        key={host.id}
        className={`${mobile ? styles.sheetCard : styles.popRow} ${isActive ? styles.itemActive : ""}`}
      >
        <button
          type="button"
          className={styles.rowMain}
          onClick={() => {
            if (!isEditing) selectHost(host.id);
          }}
          aria-current={isActive ? "true" : undefined}
        >
          <span className={styles.osBadge} aria-hidden="true">
            <OsIcon os={os} size={mobile ? 18 : 15} />
          </span>
          <span className={styles.rowInfo}>
            {isEditing ? (
              <input
                ref={renameInputRef}
                type="text"
                className={styles.renameInput}
                value={draftAlias}
                maxLength={48}
                placeholder={host.rawHost || host.name}
                disabled={savingRename}
                onClick={(e) => e.stopPropagation()}
                onChange={(e) => setDraftAlias(e.target.value)}
                onKeyDown={(e) => handleRenameKey(host, e)}
                aria-label="主机名称"
              />
            ) : (
              <span className={styles.rowTitleLine}>
                <span className={styles.rowName}>{host.name}</span>
                {host.waitingCount > 0 && (
                  <span className={styles.rowWaitPill}>{host.waitingCount} 项等你</span>
                )}
              </span>
            )}
            <span className={styles.rowSub}>
              <span className={`${styles.subDot} ${styles[`dot_${tone}`]}`} aria-hidden="true" />
              <span>{statusText}</span>
            </span>
          </span>
        </button>

        <div className={styles.rowActions}>
          {isEditing ? (
            <>
              <button
                type="button"
                className={styles.rowIconBtn}
                disabled={savingRename}
                title="保存"
                aria-label="保存主机名称"
                onClick={(e) => {
                  e.stopPropagation();
                  void commitRename(host);
                }}
              >
                <Check size={14} />
              </button>
              <button
                type="button"
                className={styles.rowIconBtn}
                disabled={savingRename}
                title="取消"
                aria-label="取消重命名"
                onClick={(e) => {
                  e.stopPropagation();
                  setEditingId(null);
                }}
              >
                <X size={14} />
              </button>
            </>
          ) : (
            <>
              {canReconnect && (
                <button
                  type="button"
                  className={styles.rowIconBtn}
                  title="重连"
                  aria-label={`重连 ${host.name}`}
                  onClick={(e) => {
                    e.stopPropagation();
                    void reconnectHost(host.id);
                  }}
                >
                  <RotateCw size={13} />
                </button>
              )}
              <button
                type="button"
                className={`${styles.rowIconBtn} ${mobile ? "" : styles.revealOnHover}`}
                title="重命名"
                aria-label={`重命名 ${host.name}`}
                onClick={(e) => {
                  e.stopPropagation();
                  startRename(host);
                }}
              >
                <Pencil size={13} />
              </button>
              {!mobile && shortcut && <kbd className={styles.kbd}>{shortcut}</kbd>}
              {isActive && <Check size={14} className={styles.activeCheck} aria-hidden="true" />}
            </>
          )}
        </div>
      </div>
    );
  };

  return (
    <div className={styles.root}>
      {singleLocalDesktop ? (
        <div className={styles.brandRow}>
          <span className={styles.brand}>
            <BrandMark size={18} />
            <span className={styles.brandName}>CrossAgents</span>
          </span>
          <button
            ref={triggerRef}
            type="button"
            className={`${styles.compactPill} ${styles[`pill_${activeTone}`]}`}
            onClick={() => setOpen((v) => !v)}
            aria-expanded={open}
            aria-haspopup="dialog"
            title={activeHost ? `${activeHost.name} · ${hostStatusText(activeHost)}` : "切换主机"}
          >
            <span className={`${styles.subDot} ${styles[`dot_${activeTone}`]}`} aria-hidden="true" />
            <span>{hostStatusText(activeHost)}</span>
            <ChevronDown size={12} className={styles.pillChevron} aria-hidden="true" />
          </button>
        </div>
      ) : (
        <button
          ref={triggerRef}
          type="button"
          className={styles.trigger}
          onClick={() => setOpen((v) => !v)}
          aria-expanded={open}
          aria-haspopup="dialog"
          aria-label={`切换主机，当前：${activeHost?.name || "本机"}`}
        >
          {showTriggerBrand && (
            <span className={styles.triggerBrand} aria-hidden="true">
              <BrandMark size={16} />
            </span>
          )}
          <span className={styles.triggerText}>
            <span className={styles.triggerName}>{activeHost?.name || "CrossAgents"}</span>
            <span className={styles.triggerSub}>
              <span className={`${styles.subDot} ${styles[`dot_${activeTone}`]}`} aria-hidden="true" />
              <span>{hostStatusText(activeHost, { includeLocalOnline: true })}</span>
            </span>
          </span>
          <span className={styles.triggerMeta}>
            {totalOtherWaiting > 0 && (narrow || railCollapsed) && (
              <span className={styles.otherWaitPill}>他机 {totalOtherWaiting}</span>
            )}
            <ChevronDown
              size={14}
              className={`${styles.chevron} ${open ? styles.chevronOpen : ""}`}
              aria-hidden="true"
            />
          </span>
        </button>
      )}

      {open &&
        !narrow &&
        createPortal(
          <div
            ref={panelRef}
            role="dialog"
            aria-label="切换主机"
            className={styles.popover}
            style={popStyle}
          >
            <div className={styles.popHead}>
              <span className={styles.popTitle}>切换主机</span>
              {isMultiHost && <kbd className={styles.kbd}>{isMac ? "⌘1–9" : "Ctrl+1–9"}</kbd>}
            </div>

            <div className={styles.popList}>
              {hosts.map((host, idx) => renderHostItem(host, idx, false))}
            </div>

            <div className={styles.popFooter}>
              {isMultiHost && railCollapsed && (
                <button
                  type="button"
                  className={styles.footerBtn}
                  onClick={() => {
                    setHostRailCollapsed(false);
                    close(!touch);
                  }}
                >
                  <PanelLeftOpen size={14} aria-hidden="true" />
                  <span>显示左侧主机栏</span>
                </button>
              )}
              <button type="button" className={`${styles.footerBtn} ${styles.footerAccent}`} onClick={openPairModal}>
                <Plus size={14} aria-hidden="true" />
                <span>配对新主机</span>
              </button>
              <button type="button" className={styles.footerBtn} onClick={openManageHosts}>
                <Settings2 size={14} aria-hidden="true" />
                <span>管理主机…</span>
              </button>
            </div>
          </div>,
          document.body,
        )}

      {open &&
        narrow &&
        createPortal(
          <div className={styles.sheetWrap}>
            <div className={styles.scrim} onClick={() => close(false)} aria-hidden="true" />
            <div
              ref={panelRef}
              role="dialog"
              aria-modal="true"
              aria-label="选择主机"
              className={styles.sheet}
            >
              <div className={styles.grabber} aria-hidden="true" />
              <div className={styles.sheetHead}>
                <span className={styles.sheetTitle}>选择主机</span>
                <span className={styles.sheetCount}>{onlineCount} 台在线</span>
              </div>

              <div className={styles.sheetList}>
                {hosts.map((host, idx) => renderHostItem(host, idx, true))}
              </div>

              <div className={styles.sheetActions}>
                <button type="button" className={styles.sheetPrimaryBtn} onClick={openPairModal}>
                  <Plus size={16} aria-hidden="true" />
                  <span>配对新主机</span>
                </button>
                <button type="button" className={styles.sheetSecondaryBtn} onClick={openManageHosts}>
                  <Settings2 size={15} aria-hidden="true" />
                  <span>管理主机</span>
                </button>
              </div>
            </div>
          </div>,
          document.body,
        )}
    </div>
  );
}
