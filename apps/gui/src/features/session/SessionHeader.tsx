import { useState, type ReactNode } from "react";
import { AppWindow, PanelRight } from "lucide-react";
import type { Agent } from "@bindings/Agent";
import type { Capabilities } from "@bindings/Capabilities";
import type { ResumeCommandResponse } from "@bindings/ResumeCommandResponse";
import type { TranscriptUsage } from "@bindings/TranscriptUsage";
import { ContextUsageButton } from "../../contextusage";
import { relationKind } from "../../lib/relations";
import { useArmed } from "../../parts";
import { NarrowBackButton } from "../../shell/BackButton";
import { ErrorBox, Icon } from "../../ui";
import { ProfileDialog } from "./ProfileDialog";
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
  homeDir,
  capabilities,
  usage,
  driver,
  execution: x,
  stopRunAction,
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
  onClose,
}: {
  agent: Agent;
  homeDir: string;
  capabilities: Capabilities | null;
  usage: TranscriptUsage | null;
  driver: string | null;
  execution?: Execution;
  stopRunAction?: ReactNode;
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
  onClose?: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const [profile, setProfile] = useState(false);
  const stop = useArmed();
  const pin = extras?.pin ?? `s:${agent.id}`;
  const { narrow, toggles, items: view } = useViewItems(pin);
  const kind = relationKind(agent);
  const leading = kind ? kind === "lead" : x?.role === "lead";
  const reviewing = kind ? kind === "reviewing" : x?.role === "reviewer";
  const task = x && !leading && x.task_id && x.task_key ? { id: x.task_id, key: x.task_key, run: x.run_id } : undefined;
  const external = agent.plugin === "external";
  const group = !!extras?.title;
  // When the Run right rail is open side-by-side on desktop (`!narrow`), RunSidePanel already renders StopRunButton at its top.
  const stopAction = extras?.actions ? (narrow ? extras.actions : null) : stopRunAction;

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
          extras={extras}
          task={task}
          reviewing={reviewing}
          onRenameAgent={onRenameAgent}
        />
        {stopAction && <span className={styles.topbarStop}>{stopAction}</span>}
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
          profile={!external && !group ? () => setProfile(!profile) : undefined}
          noResume={group}
        />
        {onClose && (
          <button className="v3-ib split-close" onClick={onClose} title="关闭这一栏" aria-label="关闭这一栏">
            <Icon name="close" size={15} />
          </button>
        )}
      </div>
      {profile && <ProfileDialog agent={agent} dir={homeDir} onClose={() => setProfile(false)} />}
      {resumeOpen && <ResumePanel data={resumeData} error={resumeError} onClose={onToggleResume} />}
      {error && (
        <div className={styles.headerError}>
          <ErrorBox error={error} />
        </div>
      )}
    </>
  );
}
