import { useState, type KeyboardEvent as ReactKeyboardEvent, type ReactNode } from "react";
import { AppWindow, PanelRight } from "lucide-react";
import type { Agent } from "@bindings/Agent";
import type { Capabilities } from "@bindings/Capabilities";
import type { RemoteNodeInfo } from "@bindings/RemoteNodeInfo";
import type { ResumeCommandResponse } from "@bindings/ResumeCommandResponse";
import type { TranscriptUsage } from "@bindings/TranscriptUsage";
import { navigate } from "../../App";
import { ErrorBox, Icon, agentModel, relationKind, useWorkGroupMembers, vendorName } from "../../components";
import { ContextUsageButton } from "../../contextusage";
import { agentStateWord } from "../../lib/conversation";
import { goesByName } from "../../lib/workGroup";
import { useArmed } from "../../parts";
import { NarrowBackButton } from "../../shell/BackButton";
import { ProfileDialog } from "./ProfileDialog";
import { SessionMoreMenu } from "./SessionMoreMenu";
import { AgentName, RemoteNodeChip, ResumePanel } from "./SessionResume";
import { useViewItems, type HeaderExtras } from "./viewItems";
import type { Execution } from "./types";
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
  remoteNode,
  remoteOs,
  isRemote,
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
  remoteNode?: RemoteNodeInfo;
  remoteOs?: "mac" | "macos" | "linux" | "windows";
  isRemote: boolean;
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
  const own = agentStateWord(agent.status);
  const state = extras?.state ?? own;
  const kind = relationKind(agent);
  const leading = kind ? kind === "lead" : x?.role === "lead";
  const reviewing = kind ? kind === "reviewing" : x?.role === "reviewer";
  const task = x && !leading && x.task_id && x.task_key ? { id: x.task_id, key: x.task_key, run: x.run_id } : undefined;
  const external = agent.plugin === "external";
  const titled = !!extras?.title;
  const named = goesByName(agent, useWorkGroupMembers());
  const topic = titled ? undefined : agent.topic?.trim() || (named ? undefined : "新对话");
  const model = agentModel(agent);
  const sub = narrow ? extras?.sub : undefined;
  const group = titled;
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
        <span className={`who-block ca-chat-titles ${styles.chatTitles}`}>
          {titled ? (
            extras!.title
          ) : topic ? (
            <span className="title ca-chat-title" title={topic}>
              {topic}
            </span>
          ) : (
            <AgentName agent={agent} onRename={onRenameAgent} />
          )}
          {sub ?? (
            <span
              className={`ca-chat-who ${styles.chatWho} ${group ? "ca-chat-who-link" : ""}`}
              title={
                group
                  ? "这是和 Leader 的对话，放在团队里看；点一下打开它自己的会话页"
                  : driver
                    ? `${vendorName(agent.plugin)}，driver ${driver}`
                    : undefined
              }
              {...(group
                ? {
                    role: "link",
                    tabIndex: 0,
                    onClick: () => navigate("s", agent.name),
                    onKeyDown: (e: ReactKeyboardEvent) => {
                      if (e.key === "Enter") navigate("s", agent.name);
                    },
                  }
                : {})}
            >
              {(topic || titled) && named && <AgentName agent={agent} small onRename={onRenameAgent} />}
              {model && (
                <span className={(topic || titled) && named ? "ca-chat-model" : undefined}>
                  {(topic || titled) && named ? "，" : ""}
                  {model}
                </span>
              )}
            </span>
          )}
        </span>
        {task ? (
          <a
            className="v3-st act"
            role="status"
            href={`#/runs/${task.run}/tasks/${task.id}`}
            title={`正在${reviewing ? "检查" : "做"}任务 #${task.key}，你的消息会排在后面`}
          >
            {reviewing ? "检查" : "在做"} #{task.key}
          </a>
        ) : (
          state && (
            <span className={`v3-st ${state.tone}`} role="status" title={"detail" in state ? state.detail : undefined}>
              {state.word}
            </span>
          )
        )}
        {isRemote && <RemoteNodeChip nodeId={agent.node ?? ""} node={remoteNode} os={remoteOs} />}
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
