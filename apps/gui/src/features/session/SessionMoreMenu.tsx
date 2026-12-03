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
        tip: item.tip,
        shortcut: item.shortcut,
        onSelect: item.onPick,
      });
    }
    if (view.length > 0) out.push({ kind: "separator" });
    if (interrupt) {
      out.push({
        key: "interrupt",
        icon: <Icon name="stop" size={13} />,
        label: "中断本轮",
        shortcut: "Esc",
        tip: "停止当前执行，保留上下文与排队消息",
        disabled: busy,
        disabledReason: busy ? "正在处理" : undefined,
        onSelect: interrupt,
      });
    }
    if (stop) {
      out.push({
        key: "stop",
        icon: <Icon name="close" size={13} />,
        danger: true,
        armed: stopArmed,
        label: stopArmed ? "确认重启进程并撤回排队" : "重启会话进程…",
        tip: "卡死时强停并重置后台进程，同时撤回排队消息；下次发消息会重新启动",
        disabled: busy,
        disabledReason: busy ? "正在处理" : undefined,
        keepOpen: !stopArmed,
        onSelect: () => stop(() => setOpen(false)),
      });
    }
    if (interruptTask) {
      out.push({
        key: "interrupt-task",
        icon: <Icon name="stop" size={13} />,
        label: `中断任务 #${interruptTask.key}`,
        tip: "这次执行记为被你打断，会话回到项目里，Leader 收到通知后改派",
        disabled: busy,
        disabledReason: busy ? "正在处理" : undefined,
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
        tip: "终止整个团队任务",
        confirm: "确认终止团队任务",
        disabled: busy || cancelTeamRun.stopping,
        disabledReason: busy || cancelTeamRun.stopping ? "正在处理" : undefined,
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
          tip: item.tip,
          shortcut: item.shortcut,
          onSelect: item.onPick,
        });
      }
      out.push({ kind: "separator" });
    }
    out.push({
      key: "resume",
      icon: <Icon name="terminal" size={13} />,
      label: resume ? "收起终端恢复" : "终端恢复",
      tip: "复制终端恢复命令",
      onSelect: toggleResume,
    });
    if (graph) {
      out.push({
        key: "graph",
        icon: <Icon name="branch" size={13} />,
        label: "提交图",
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
          title="更多操作"
          label="更多操作"
        />
      )}
    </span>
  );
}
