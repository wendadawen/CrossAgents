import { useCallback, useEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type ReactNode } from "react";
import { Ellipsis } from "lucide-react";
import { Icon } from "../../components";
import { useBackHandler } from "../../lib/useBackHandler";
import type { HeaderMenuItem } from "./types";

/**
 * One row of the header's ⋯: an icon and a short label; what it does in more words is its
 * hover tip (the page's TitleTipLayer), not a second line.
 */
function MoreItem({
  item,
  icon,
  label,
  tip,
  className,
  disabled,
  onClick,
}: {
  item?: string;
  icon?: ReactNode;
  label: ReactNode;
  tip?: string;
  className?: string;
  disabled?: boolean;
  onClick: () => void;
}) {
  return (
    <button role="menuitem" data-item={item} className={className} disabled={disabled} title={tip} onClick={onClick}>
      {icon ?? <span className="icon more-icon-gap" aria-hidden="true" />}
      <span className="more-text">
        <span>{label}</span>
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
  stop,
  toggleResume,
  graph,
  profile,
  noResume,
  extra,
}: {
  view: HeaderMenuItem[];
  noResume?: boolean;
  busy: boolean;
  stopArmed: boolean;
  resume: boolean;
  interrupt?: () => void;
  interruptTask?: { key: string; onPick: () => void };
  extra?: HeaderMenuItem[];
  stop?: (close: () => void) => void;
  toggleResume: () => void;
  graph?: () => void;
  profile?: () => void;
}) {
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLSpanElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const close = useCallback((focus = true) => {
    setOpen(false);
    if (focus) button.current?.focus();
  }, []);
  useBackHandler(open, () => close(false));
  useEffect(() => {
    if (!open) return;
    ref.current?.querySelector<HTMLButtonElement>('[role="menuitem"]:not(:disabled)')?.focus();
    const away = (e: MouseEvent) => {
      if (!ref.current?.contains(e.target as Node)) close(false);
    };
    window.addEventListener("mousedown", away);
    return () => window.removeEventListener("mousedown", away);
  }, [open, close]);

  function onKey(e: ReactKeyboardEvent) {
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      close();
      return;
    }
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp" && e.key !== "Home" && e.key !== "End") return;
    const items = [...(ref.current?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]:not(:disabled)') ?? [])];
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

  return (
    <span className="more-anchor" ref={ref} onKeyDown={open ? onKey : undefined}>
      <button
        ref={button}
        className={`v3-ib more-toggle ${open ? "on" : ""}`}
        onClick={() => setOpen(!open)}
        title="更多"
        aria-label="更多操作"
        aria-haspopup="menu"
        aria-expanded={open}
      >
        <Ellipsis size={16} strokeWidth={1.75} absoluteStrokeWidth aria-hidden="true" className="icon" />
      </button>
      {open && (
        <div className="more-menu" role="menu" aria-label="更多操作">
          {view.map((item) => (
            <MoreItem
              key={item.key}
              icon={item.icon ? <Icon name={item.icon} size={13} /> : undefined}
              label={item.label}
              tip={item.sub}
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
              tip="停下正在跑的这一轮；进程、上下文和排队的消息都留着"
              disabled={busy}
              onClick={pick(interrupt)}
            />
          )}
          {stop && (
            <MoreItem
              icon={<Icon name="close" size={13} />}
              className={stopArmed ? "danger armed" : undefined}
              label={stopArmed ? "再点一次，停止进程" : "停止进程…"}
              tip="结束 agent 进程，撤回还在排队的消息；下次发消息会重新启动"
              disabled={busy}
              onClick={() => stop(() => close())}
            />
          )}
          {interruptTask && (
            <MoreItem
              icon={<Icon name="stop" size={13} />}
              label={`中断任务 #${interruptTask.key}`}
              tip="这次执行记为被你打断，会话回到项目里，Leader 收到通知后改派"
              disabled={busy}
              onClick={pick(interruptTask.onPick)}
            />
          )}
          {(interrupt || interruptTask || stop) && <div className="more-sep" role="separator" />}
          {extra?.map((item) => (
            <MoreItem
              key={item.key}
              icon={item.icon ? <Icon name={item.icon} size={13} /> : undefined}
              className={item.danger ? "danger" : undefined}
              label={item.label}
              tip={item.sub}
              onClick={pick(item.onPick)}
            />
          ))}
          {!!extra?.length && <div className="more-sep" role="separator" />}
          {!noResume && (
            <MoreItem
              icon={<Icon name="terminal" size={13} />}
              label={resume ? "收起终端恢复" : "终端恢复"}
              tip="复制原生恢复命令，在终端里用同一个 session id 接着聊"
              onClick={pick(toggleResume)}
            />
          )}
          {profile && (
            <MoreItem
              item="profile"
              icon={<Icon name="account" size={13} />}
              label="名片"
              tip="名字、头像和模型"
              onClick={pick(profile)}
            />
          )}
          {graph && (
            <MoreItem
              icon={<Icon name="branch" size={13} />}
              label="提交图"
              tip="在右侧工具列看这个会话检出的提交：HEAD 和本地分支"
              onClick={pick(graph)}
            />
          )}
        </div>
      )}
    </span>
  );
}
