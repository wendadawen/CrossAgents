import { useState } from "react";
import { AppWindow } from "lucide-react";
import type { Agent } from "@bindings/Agent";
import type { RosterEntry } from "@bindings/RosterEntry";
import type { SessionTitle } from "../../lib/sessionTitle";
import type { DeliveryStatus } from "@bindings/DeliveryStatus";
import { activityWord, taskWord } from "../../lib/taskWord";
import type { Capabilities } from "@bindings/Capabilities";
import type { ResumeCommandResponse } from "@bindings/ResumeCommandResponse";
import type { RunDetail } from "@bindings/RunDetail";
import type { TranscriptUsage } from "@bindings/TranscriptUsage";
import { ContextUsageButton } from "./ContextUsageButton";
import { relationKind } from "../../lib/relations";
import { runHash } from "../../lib/routes";
import { useArmed } from "../../lib/useArmed";
import { NarrowBackButton } from "../../shell/BackButton";
import { ErrorBox } from "../../ui";
import { SessionHeaderTitle } from "./SessionHeaderTitle";
import { SessionMoreMenu } from "./SessionMoreMenu";
import { ResumePanel } from "./SessionResume";
import type { ToolControl } from "../../state/paneTypes";
import type { Execution } from "./types";
import { useViewItems, type HeaderExtras } from "./viewItems";
import styles from "./Session.module.css";

/**
 * The conversation's header: its title, who and which model, one state word while it works or
 * failed, and on the right the context ring, view toggles and ⋯.
 */
export function SessionHeader({
  agent,
  capabilities,
  delivery,
  waitsForPerson,
  usage,
  driver,
  execution: x,
  runs,
  identity,
  cancelTeamRun,
  resumeOpen,
  resumeData,
  resumeError,
  onToggleResume,
  onRenameTitle,
  onCancelTurn,
  onInterruptTask,
  onStopAgent,
  extras,
  toolControl,
}: {
  agent: Agent;
  capabilities: Capabilities | null;
  delivery: DeliveryStatus;
  waitsForPerson: boolean;
  usage: TranscriptUsage | null;
  driver: string | null;
  execution?: Execution;
  runs: RunDetail[];
  identity?: RosterEntry;
  cancelTeamRun?: { stopping: boolean; onPick: () => Promise<unknown> };
  resumeOpen: boolean;
  resumeData?: ResumeCommandResponse | null;
  resumeError?: string;
  onToggleResume: () => void;
  onRenameTitle: (title: SessionTitle, draft: string) => Promise<unknown>;
  onCancelTurn: () => Promise<unknown>;
  onInterruptTask: () => Promise<unknown>;
  onStopAgent: () => Promise<unknown>;
  extras?: HeaderExtras;
  toolControl: ToolControl;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const stop = useArmed();
  const { narrow, items: view } = useViewItems();
  const kind = relationKind(agent);
  const leading = kind ? kind === "lead" : x?.role === "lead";
  const taskDetail = x ? runs.find((d) => d.run.id === x.run_id) : undefined;
  const taskRun = taskDetail?.run;
  const assignedTask = taskDetail?.tasks.find((t) => t.id === x?.task_id);
  const task =
    x && !leading && x.task_id && x.task_key
      ? {
          id: x.task_id,
          key: x.task_key,
          href: taskRun ? runHash(taskRun, x.task_id) : undefined,
          word: assignedTask && taskDetail ? taskWord(assignedTask, taskDetail.tasks, taskDetail.task_activity?.[assignedTask.id], taskDetail.task_verification?.[assignedTask.id]) : activityWord(undefined),
        }
      : undefined;

  async function run(action: () => Promise<unknown>) {
    setBusy(true);
    setError(undefined);
    try {
      await action();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      <div className={`topbar ca-chat-head ${styles.chatHead}`}>
        <NarrowBackButton label="返回对话列表" />
        <SessionHeaderTitle
          agent={agent}
          driver={driver}
          narrow={narrow}
          identity={identity}
          extras={extras}
          task={task}
          delivery={delivery}
          waitsForPerson={waitsForPerson}
          onRenameTitle={onRenameTitle}
        />
        <ContextUsageButton agent={agent} usage={usage} />
        <button
          type="button"
          className={`v3-ib view-toggle ${toolControl.open ? "on" : ""}`}
          onClick={toolControl.toggle}
          title="工具与浏览器"
          aria-label="工具与浏览器"
          aria-pressed={toolControl.open}
        >
          <AppWindow size={16} strokeWidth={1.75} absoluteStrokeWidth aria-hidden="true" className="icon" />
        </button>
        <SessionMoreMenu
          view={view}
          busy={busy}
          stopArmed={stop.armed}
          resume={resumeOpen}
          interrupt={agent.status === "running" && capabilities?.interrupt !== false ? () => run(onCancelTurn) : undefined}
          interruptTask={task ? { key: task.key, onPick: () => void run(onInterruptTask) } : undefined}
          cancelTeamRun={
            cancelTeamRun
              ? { stopping: cancelTeamRun.stopping, onPick: () => void run(cancelTeamRun.onPick) }
              : undefined
          }
          extra={extras?.menu}
          stop={
            agent.status !== "stopped"
              ? (close) =>
                  stop.click(() => {
                    close();
                    void run(onStopAgent);
                  })
              : undefined
          }
          toggleResume={onToggleResume}
        />
      </div>
      {resumeOpen && <ResumePanel data={resumeData} error={resumeError} onClose={onToggleResume} />}
      {error && (
        <div className={styles.headerError}>
          <ErrorBox error={error} />
        </div>
      )}
    </>
  );
}
