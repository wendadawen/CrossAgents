import { useState } from "react";
import { AppWindow, PanelRight } from "lucide-react";
import type { Agent } from "@bindings/Agent";
import type { Capabilities } from "@bindings/Capabilities";
import type { ResumeCommandResponse } from "@bindings/ResumeCommandResponse";
import type { RunDetail } from "@bindings/RunDetail";
import type { TranscriptUsage } from "@bindings/TranscriptUsage";
import { ContextUsageButton } from "./ContextUsageButton";
import { relationKind } from "../../lib/relations";
import { runHash } from "../../lib/routes";
import { useArmed } from "../../lib/useArmed";
import { NarrowBackButton } from "../../shell/BackButton";
import { ErrorBox, Icon } from "../../ui";
import { SessionHeaderTitle } from "./SessionHeaderTitle";
import { SessionMoreMenu } from "./SessionMoreMenu";
import { ResumePanel } from "./SessionResume";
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
  usage,
  driver,
  execution: x,
  runs,
  members,
  cancelTeamRun,
  resumeOpen,
  resumeData,
  resumeError,
  onToggleResume,
  onRenameAgent,
  onCancelTurn,
  onInterruptTask,
  onStopAgent,
  onOpenGraph,
  extras,
}: {
  agent: Agent;
  capabilities: Capabilities | null;
  usage: TranscriptUsage | null;
  driver: string | null;
  execution?: Execution;
  runs: RunDetail[];
  members: Set<string>;
  cancelTeamRun?: { stopping: boolean; onPick: () => Promise<unknown> };
  resumeOpen: boolean;
  resumeData?: ResumeCommandResponse | null;
  resumeError?: string;
  onToggleResume: () => void;
  onRenameAgent: (name: string) => Promise<unknown>;
  onCancelTurn: () => Promise<unknown>;
  onInterruptTask: () => Promise<unknown>;
  onStopAgent: () => Promise<unknown>;
  onOpenGraph: () => void;
  extras?: HeaderExtras;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const stop = useArmed();
  const pin = extras?.pin ?? `s:${agent.id}`;
  const { narrow, toggles, items: view } = useViewItems(pin);
  const kind = relationKind(agent);
  const leading = kind ? kind === "lead" : x?.role === "lead";
  const reviewing = kind ? kind === "reviewing" : x?.role === "reviewer";
  const taskRun = x ? runs.find((d) => d.run.id === x.run_id)?.run : undefined;
  const task =
    x && !leading && x.task_id && x.task_key
      ? {
          id: x.task_id,
          key: x.task_key,
          href: taskRun ? runHash(taskRun, x.task_id) : undefined,
        }
      : undefined;
  const external = agent.plugin === "external";
  const group = !!extras?.title;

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
          members={members}
          extras={extras}
          task={task}
          reviewing={reviewing}
          onRenameAgent={onRenameAgent}
        />
        <ContextUsageButton agent={agent} usage={usage} variant="topbar" />
        {toggles.map((t) => (
          <button
            key={t.key}
            type="button"
            className={`v3-ib view-toggle ${t.on ? "on" : ""}`}
            onClick={t.onPick}
            title={t.tip}
            aria-label={t.tip}
            aria-pressed={t.on}
          >
            {t.key === "rail" ? (
              <PanelRight size={16} strokeWidth={1.75} absoluteStrokeWidth aria-hidden="true" className="icon" />
            ) : t.key === "tools" ? (
              <AppWindow size={16} strokeWidth={1.75} absoluteStrokeWidth aria-hidden="true" className="icon" />
            ) : (
              <Icon name={t.icon} size={16} />
            )}
          </button>
        ))}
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
          graph={!external && !group ? onOpenGraph : undefined}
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
