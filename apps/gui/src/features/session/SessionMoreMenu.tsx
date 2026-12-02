import { useMemo, useRef, useState } from "react";
import { Ellipsis } from "lucide-react";
import { Icon } from "../../ui";
import { Menu, type MenuItem } from "../../ui/Menu";
import type { HeaderMenuItem } from "./types";
import styles from "./Session.module.css";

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
  const button = useRef<HTMLButtonElement>(null);

  const items = useMemo<MenuItem[]>(() => {
    const out: MenuItem[] = [];
    for (const item of view) {
      out.push({
        key: item.key,
        icon: item.icon ? <Icon name={item.icon} size={13} /> : undefined,
        label: item.label,
        sub: item.sub,
        onSelect: item.onPick,
      });
    }
    if (view.length > 0) out.push({ kind: "separator" });
    if (interrupt) {
      out.push({
        key: "interrupt",
        icon: <Icon name="stop" size={13} />,
        label: (
          <>
            中断本轮 <kbd>Esc</kbd>
          </>
        ),
        sub: "停下当前输出，保留上下文与排队",
        tip: "停止当前执行，保留上下文与排队消息",
        disabled: busy,
        onSelect: interrupt,
      });
    }
    if (stop) {
      out.push({
        key: "stop",
        icon: <Icon name="close" size={13} />,
        danger: stopArmed,
        armed: stopArmed,
        label: stopArmed ? "再点一次，重启进程" : "重启会话进程…",
        sub: "卡死时强停并重置后台进程，同时撤回排队消息",
        tip: "卡死时强停并重置后台进程，同时撤回排队消息；下次发消息会重新启动",
        disabled: busy,
        keepOpen: !stopArmed,
        onSelect: () => stop(() => setOpen(false)),
      });
    }
    if (interruptTask) {
      out.push({
        key: "interrupt-task",
        icon: <Icon name="stop" size={13} />,
        label: `中断任务 #${interruptTask.key}`,
        sub: "打断本次执行，交回 Leader 改派",
        tip: "这次执行记为被你打断，会话回到项目里，Leader 收到通知后改派",
        disabled: busy,
        onSelect: interruptTask.onPick,
      });
    }
    if (cancelTeamRun) {
      out.push({
        key: "cancel-team-run",
        dataItem: "cancel-team-run",
        icon: <Icon name="stop" size={13} />,
        danger: true,
        label: cancelTeamRun.stopping ? "正在终止…" : "终止团队任务",
        sub: "立即终止整个多智能体团队任务（不只是打断当前回复）",
        tip: "立即终止整个多智能体团队任务（不只是打断当前回复）",
        disabled: busy || cancelTeamRun.stopping,
        onSelect: cancelTeamRun.onPick,
      });
    }
    if (interrupt || interruptTask || cancelTeamRun || stop) out.push({ kind: "separator" });
    if (extra?.length) {
      for (const item of extra) {
        out.push({
          key: item.key,
          icon: item.icon ? <Icon name={item.icon} size={13} /> : undefined,
          danger: item.danger,
          label: item.label,
          sub: item.sub,
          onSelect: item.onPick,
        });
      }
      out.push({ kind: "separator" });
    }
    out.push({
      key: "resume",
      icon: <Icon name="terminal" size={13} />,
      label: resume ? "收起终端恢复" : "终端恢复",
      sub: "复制终端恢复命令接着聊",
      tip: "复制原生恢复命令，在终端里用同一个 session id 接着聊",
      onSelect: toggleResume,
    });
    if (graph) {
      out.push({
        key: "graph",
        icon: <Icon name="branch" size={13} />,
        label: "提交图",
        sub: "HEAD 和本地分支",
        tip: "在右侧工具列看这个会话检出的提交：HEAD 和本地分支",
        onSelect: graph,
      });
    }
    return out;
  }, [view, busy, stopArmed, resume, interrupt, interruptTask, cancelTeamRun, stop, toggleResume, graph, extra]);

  return (
    <span className={`more-anchor ${styles.moreAnchor}`}>
      <button
        ref={button}
        type="button"
        className={`v3-ib more-toggle ${open ? `on ${styles.moreToggle}` : styles.moreToggle}`}
        onClick={() => setOpen((v) => !v)}
        title="更多"
        aria-label="更多操作"
        aria-haspopup="menu"
        aria-expanded={open}
      >
        <Ellipsis size={16} strokeWidth={1.75} absoluteStrokeWidth aria-hidden="true" className="icon" />
      </button>
      {open && (
        <Menu
          anchorRef={button}
          items={items}
          onClose={() => setOpen(false)}
          align="end"
          sheetOnNarrow
          title="更多操作"
          label="更多操作"
          menuClassName={`more-menu ${styles.moreMenu}`}
        />
      )}
    </span>
  );
}
