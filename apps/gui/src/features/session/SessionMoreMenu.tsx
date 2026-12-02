import { useCallback, useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type KeyboardEvent as ReactKeyboardEvent, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { Ellipsis } from "lucide-react";
import { Icon } from "../../ui";
import { useBackHandler } from "../../lib/useBackHandler";
import { getVisualViewportBox, placeFloating, type Placement } from "../../ui/floating";
import type { HeaderMenuItem } from "./types";
import styles from "./Session.module.css";

/**
 * One row of the header's ⋯: an icon, a concise label, and optional subtitle;
 * full details stay on hover via `title`.
 */
function MoreItem({
  item,
  icon,
  label,
  sub,
  tip,
  className,
  disabled,
  onClick,
}: {
  item?: string;
  icon?: ReactNode;
  label: ReactNode;
  sub?: string;
  tip?: string;
  className?: string;
  disabled?: boolean;
  onClick: () => void;
}) {
  return (
    <button role="menuitem" data-item={item} className={className} disabled={disabled} title={tip ?? sub} onClick={onClick}>
      {icon ?? <span className="icon more-icon-gap" aria-hidden="true" />}
      <span className="more-text">
        <span>{label}</span>
        {sub && <small>{sub}</small>}
      </span>
    </button>
  );
}

/**
 * The header's less frequent actions, behind one `⋯` so the name keeps its room on any width.
 */
export function SessionMoreMenu({
  view,
  busy,
  stopArmed,
  resume,
  interrupt,
  interruptTask,
  cancelTeamRun,
  stop,
  toggleResume,
  graph,
  extra,
}: {
  view: HeaderMenuItem[];
  busy: boolean;
  stopArmed: boolean;
  resume: boolean;
  interrupt?: () => void;
  interruptTask?: { key: string; onPick: () => void };
  cancelTeamRun?: { stopping: boolean; onPick: () => void };
  extra?: HeaderMenuItem[];
  stop?: (close: () => void) => void;
  toggleResume: () => void;
  graph?: () => void;
}) {
  const [open, setOpen] = useState(false);
  const [place, setPlace] = useState<Placement | null>(null);
  const ref = useRef<HTMLSpanElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);

  const close = useCallback((focus = true) => {
    setOpen(false);
    if (focus) button.current?.focus();
  }, []);

  const reposition = useCallback(() => {
    const trigger = button.current;
    const menu = menuRef.current;
    if (!trigger || !menu) return;
    const r = trigger.getBoundingClientRect();
    const vv = getVisualViewportBox();
    if (r.bottom < vv.offsetTop || r.top > vv.offsetTop + vv.height || r.right < vv.offsetLeft || r.left > vv.offsetLeft + vv.width) {
      setOpen(false);
      return;
    }
    const next = placeFloating(
      { top: r.top, left: r.left, width: r.width, height: r.height },
      { width: menu.offsetWidth, height: menu.scrollHeight },
      vv,
      { align: "end", gap: 6, margin: 8 },
    );
    setPlace((old) =>
      old && old.top === next.top && old.left === next.left && old.maxWidth === next.maxWidth && old.maxHeight === next.maxHeight ? old : next,
    );
  }, []);

  useLayoutEffect(() => {
    if (!open) {
      setPlace(null);
      return;
    }
    reposition();
  }, [open, reposition, view.length, extra?.length, stopArmed, resume, busy]);

  useBackHandler(open, () => close(false));

  useEffect(() => {
    if (!open) return;
    menuRef.current?.querySelector<HTMLButtonElement>('[role="menuitem"]:not(:disabled)')?.focus();
    const away = (e: PointerEvent) => {
      const target = e.target as Node;
      if (ref.current?.contains(target) || menuRef.current?.contains(target)) return;
      close(false);
    };
    const follow = (e: Event) => {
      if (e.target instanceof Node && menuRef.current?.contains(e.target)) return;
      reposition();
    };
    const vv = window.visualViewport;
    window.addEventListener("pointerdown", away);
    window.addEventListener("resize", follow);
    window.addEventListener("scroll", follow, true);
    vv?.addEventListener("resize", follow);
    vv?.addEventListener("scroll", follow);
    return () => {
      window.removeEventListener("pointerdown", away);
      window.removeEventListener("resize", follow);
      window.removeEventListener("scroll", follow, true);
      vv?.removeEventListener("resize", follow);
      vv?.removeEventListener("scroll", follow);
    };
  }, [open, close, reposition]);

  function onKey(e: ReactKeyboardEvent) {
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      close();
      return;
    }
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp" && e.key !== "Home" && e.key !== "End") return;
    const items = [...(menuRef.current?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]:not(:disabled)') ?? [])];
    if (!items.length) return;
    e.preventDefault();
    const at = items.indexOf(document.activeElement as HTMLButtonElement);
    const next =
      e.key === "Home"
        ? 0
        : e.key === "End"
          ? items.length - 1
          : (at + (e.key === "ArrowDown" ? 1 : -1) + items.length) % items.length;
    items[next].focus();
  }

  const pick = (action: () => void) => () => {
    close();
    action();
  };

  const menuStyle: CSSProperties = place
    ? { top: place.top, left: place.left, bottom: "auto", maxWidth: place.maxWidth, maxHeight: place.maxHeight }
    : { top: 0, left: 0, bottom: "auto", visibility: "hidden" };

  return (
    <span className={`more-anchor ${styles.moreAnchor}`} ref={ref}>
      <button
        ref={button}
        type="button"
        className={`v3-ib more-toggle ${open ? `on ${styles.moreToggle}` : styles.moreToggle}`}
        onClick={() => setOpen(!open)}
        title="更多"
        aria-label="更多操作"
        aria-haspopup="menu"
        aria-expanded={open}
      >
        <Ellipsis size={16} strokeWidth={1.75} absoluteStrokeWidth aria-hidden="true" className="icon" />
      </button>
      {open &&
        createPortal(
          <div ref={menuRef} className={`more-menu ${styles.moreMenu}`} role="menu" aria-label="更多操作" style={menuStyle} onKeyDown={onKey}>
            {view.map((item) => (
              <MoreItem
                key={item.key}
                icon={item.icon ? <Icon name={item.icon} size={13} /> : undefined}
                label={item.label}
                sub={item.sub}
                onClick={pick(item.onPick)}
              />
            ))}
            {view.length > 0 && <div className="more-sep" role="separator" />}
            {interrupt && (
              <MoreItem
                icon={<Icon name="stop" size={13} />}
                label={
                  <>
                    中断本轮 <kbd>Esc</kbd>
                  </>
                }
                sub="停下当前输出，保留上下文与排队"
                tip="停下正在跑的这一轮；进程、上下文和排队的消息都留着"
                disabled={busy}
                onClick={pick(interrupt)}
              />
            )}
            {stop && (
              <MoreItem
                icon={<Icon name="close" size={13} />}
                className={stopArmed ? "danger armed" : undefined}
                label={stopArmed ? "再点一次，重启进程" : "重启会话进程…"}
                sub="卡死时强停并重置后台进程，同时撤回排队消息"
                tip="卡死时强停并重置后台进程，同时撤回排队消息；下次发消息会重新启动"
                disabled={busy}
                onClick={() => stop(() => close())}
              />
            )}
            {interruptTask && (
              <MoreItem
                icon={<Icon name="stop" size={13} />}
                label={`中断任务 #${interruptTask.key}`}
                sub="打断本次执行，交回 Leader 改派"
                tip="这次执行记为被你打断，会话回到项目里，Leader 收到通知后改派"
                disabled={busy}
                onClick={pick(interruptTask.onPick)}
              />
            )}
            {cancelTeamRun && (
              <MoreItem
                item="cancel-team-run"
                icon={<Icon name="stop" size={13} />}
                className="danger"
                label={cancelTeamRun.stopping ? "正在终止…" : "终止团队任务"}
                sub="立即终止整个多智能体团队任务（不只是打断当前回复）"
                tip="立即终止整个多智能体团队任务（不只是打断当前回复）"
                disabled={busy || cancelTeamRun.stopping}
                onClick={pick(cancelTeamRun.onPick)}
              />
            )}
            {(interrupt || interruptTask || cancelTeamRun || stop) && <div className="more-sep" role="separator" />}
            {extra?.map((item) => (
              <MoreItem
                key={item.key}
                icon={item.icon ? <Icon name={item.icon} size={13} /> : undefined}
                className={item.danger ? "danger" : undefined}
                label={item.label}
                sub={item.sub}
                onClick={pick(item.onPick)}
              />
            ))}
            {!!extra?.length && <div className="more-sep" role="separator" />}
            <MoreItem
              icon={<Icon name="terminal" size={13} />}
              label={resume ? "收起终端恢复" : "终端恢复"}
              sub="复制终端恢复命令接着聊"
              tip="复制原生恢复命令，在终端里用同一个 session id 接着聊"
              onClick={pick(toggleResume)}
            />
            {graph && (
              <MoreItem
                icon={<Icon name="branch" size={13} />}
                label="提交图"
                sub="HEAD 和本地分支"
                tip="在右侧工具列看这个会话检出的提交：HEAD 和本地分支"
                onClick={pick(graph)}
              />
            )}
          </div>,
          document.body,
        )}
    </span>
  );
}
