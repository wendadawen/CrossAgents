import { useState, type ReactNode } from "react";
import type { Run } from "@bindings/Run";
import type { RunDetail } from "@bindings/RunDetail";
import { CiteContext } from "./SessionMessage";
import { SessionBody } from "./SessionBody";
import { SessionDock } from "./SessionDock";
import { SessionHeader } from "./SessionHeader";
import { SessionLoading } from "./SessionLoading";
import { SessionRail } from "./SessionRail";
import { SideSlot, ToolDetailContext } from "./sessionContext";
import { deriveSessionViewState } from "./sessionViewModel";
import type { HeaderExtras, RoundMark } from "./types";
import { useSessionData } from "./useSessionData";
import { useSessionShell } from "./useSessionShell";
import railStyles from "./SessionRail.module.css";

/**
 * A conversation with one agent. A work group page builds on this view by passing `head`,
 * `top`, `bottom`, `side`, and `rounds`.
 */
export function SessionPage({
  name,
  startRoundWorkId,
  historyOnly = false,
  activeRun,
  contextRun,
  onRunStopped,
  questionId,
  questionRoundId,
  focusMessageId,
  focusSegment,
  head,
  top,
  bottom,
  side: sideProp,
  sideLabel: sideLabelProp = "上下文",
  sideRequested = false,
  onDismissSideRequest,
  rounds,
}: {
  name: string;
  startRoundWorkId?: string;
  historyOnly?: boolean;
  activeRun?: Run;
  contextRun?: RunDetail;
  onRunStopped?: () => void;
  questionId?: string;
  questionRoundId?: string;
  focusMessageId?: string;
  focusSegment?: string;
  head?: HeaderExtras;
  top?: ReactNode;
  bottom?: ReactNode;
  side?: ReactNode;
  sideLabel?: string;
  sideRequested?: boolean;
  onDismissSideRequest?: () => void;
  rounds?: RoundMark[];
}) {
  const data = useSessionData(name, activeRun, onRunStopped);
  const [cite, setCite] = useState<{ n: number; text: string }>();

  const transcript = data.transcript;
  const side = sideProp;
  const sideLabel = sideLabelProp;
  const shell = useSessionShell(Boolean(side), sideRequested, onDismissSideRequest);

  if (!transcript) {
    return (
      <SessionLoading
        name={name}
        error={data.error}
        agents={data.agents.data}
        members={data.members}
        head={head}
        onReload={data.reload}
      />
    );
  }

  const { agent, capabilities, entries, usage } = transcript;
  const runs = contextRun ? [contextRun, ...(data.tree.data ?? []).filter(row => row.run.id !== contextRun.run.id)] : data.tree.data ?? [];
  const everyone = data.agents.data ?? [];
  const led = data.ledRuns.data ?? [];
  const view = deriveSessionViewState({ transcript, runs, led, everyone });

  const citeText = (raw: string) => {
    const quoted = raw
      .trim()
      .split(/\r?\n/)
      .map((l) => `> ${l}`)
      .join("\n");
    if (!quoted) return;
    setCite((prev) => ({ n: (prev?.n ?? 0) + 1, text: quoted }));
  };

  return (
    <CiteContext.Provider value={agent.archived_at ? undefined : citeText}>
      <ToolDetailContext.Provider value={data.useToolCallDetail}>
        <SideSlot.Provider
          value={{
            hasSide: shell.hasSide,
            narrow: !shell.rail,
            open: shell.drawer,
            toggle: shell.toggleSide,
            reply: shell.reply,
            dismissRequest: shell.dismissRequest,
            railLabel: sideLabel,
          }}
        >
          <section
            className="pane ca-chat"
            ref={shell.measure}
          >
            <SessionHeader
              agent={agent}
              capabilities={capabilities}
              delivery={transcript.delivery}
              waitsForPerson={Boolean(data.questions.data?.items.some((item) => item.from === agent.id && item.status === "open" && item.kind === "question"))}
              usage={usage}
              driver={transcript.driver}
              execution={data.execution.data?.execution}
              runs={runs}
              members={data.members}
              cancelTeamRun={historyOnly ? undefined : data.cancelTeamRun}
              resumeOpen={data.resumeOpen}
              resumeData={data.resumeData}
              resumeError={data.resumeError}
              onToggleResume={data.toggleResume}
              onRenameAgent={data.actions.renameAgent}
              onCancelTurn={data.actions.cancelTurn}
              onInterruptTask={data.actions.interruptTask}
              onStopAgent={data.actions.stopAgent}
              extras={head}
            />
            <div className={railStyles.content}>
              <div className={railStyles.conversation}>
                {head?.below}
                <SessionBody
                  agent={agent}
                  led={led}
                  execution={data.execution.data?.execution}
                  live={view.live}
                  entries={entries}
                  hasMore={!!transcript.has_more}
                  olderCount={Math.max(0, (transcript.total_entries ?? 0) - entries.length)}
                  fetchEarlier={data.fetchEarlier}
                  questionItems={data.questions.data?.items ?? []}
                  everyone={everyone}
                  members={data.members}
                  runs={runs}
                  top={top}
                  bottom={bottom}
                  rounds={rounds}
                  segments={view.segments}
                  focusMessageId={focusMessageId}
                  focusSegment={focusSegment}
                  outgoing={data.outgoing}
                  onSendNow={data.actions.sendMessageNow}
                  onWithdraw={data.actions.withdrawMessage}
                  onRetryOutbox={data.actions.retryOutbox}
                  onDismissOutbox={data.actions.dismissOutbox}
                />
                {!historyOnly && <SessionDock
                  name={agent.id}
                  team={data.members.has(agent.id)}
                  startRoundWorkId={startRoundWorkId}
                  agent={agent}
                  capabilities={capabilities}
                  driver={transcript.driver}
                  delivery={transcript.delivery}
                  everyone={everyone}
                  questions={data.questions}
                  queued={view.queued}
                  pendingPlans={side ? [] : view.pendingPlans}
                  mates={view.mates}
                  poisoned={view.poisoned}
                  cite={cite}
                  questionId={side ? undefined : questionId}
                  questionRoundId={questionRoundId}
                  hasSide={Boolean(side)}
                  narrow={shell.narrow}
                  onPlanDone={data.reload}
                  onUnarchive={data.actions.unarchiveAgent}
                  onFocusComposer={shell.focusComposer}
                  onNewChat={data.actions.selectWorkspace}
                  onAnswerQuestion={data.actions.answerHumanItem}
                  onDismissQuestion={data.actions.dismissHumanItem}
                />}
              </div>
              <SessionRail
                paneRef={shell.paneRef}
                drawerRef={shell.drawerRef}
                rail={shell.rail}
                drawer={shell.drawer}
                side={side}
                sideLabel={sideLabel}
                onClose={shell.closeSide}
              />
            </div>
          </section>
        </SideSlot.Provider>
      </ToolDetailContext.Provider>
    </CiteContext.Provider>
  );
}
