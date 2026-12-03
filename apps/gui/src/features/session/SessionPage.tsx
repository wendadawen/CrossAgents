import { useState, type ReactNode } from "react";
import type { Run } from "@bindings/Run";
import { CiteContext } from "./SessionMessage";
import { TeamPanel } from "./RunSidePage";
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
import workStyles from "./WorkSide.module.css";

/**
 * A conversation with one agent. A work group page builds on this view by passing `head`,
 * `top`, `bottom`, `side`, and `rounds`.
 */
export function SessionPage({
  name,
  activeRun,
  onRunStopped,
  questionId,
  focusMessageId,
  focusSegment,
  head,
  top,
  bottom,
  side: sideProp,
  sideLabel: sideLabelProp = "侧栏",
  rounds,
}: {
  name: string;
  activeRun?: Run;
  onRunStopped?: () => void;
  questionId?: string;
  focusMessageId?: string;
  focusSegment?: string;
  head?: HeaderExtras;
  top?: ReactNode;
  bottom?: ReactNode;
  side?: ReactNode;
  sideLabel?: string;
  rounds?: RoundMark[];
}) {
  const data = useSessionData(name, activeRun, onRunStopped);
  const [cite, setCite] = useState<{ n: number; text: string }>();

  const transcript = data.transcript;
  const teamIds = transcript?.team ?? [];
  const teamSide =
    transcript?.work_id && teamIds.length > 0 ? (
      <div className={`${workStyles.workSide} ${workStyles.workSideInRail}`}>
        <TeamPanel
          workId={transcript.work_id}
          team={teamIds}
          repo={transcript.agent.cwd}
          lead={transcript.agent.id}
          agents={data.agents.data}
          resetKey={transcript.work_id}
          spend={transcript.conversation_cost_usd}
        />
      </div>
    ) : undefined;
  const side = sideProp ?? teamSide;
  const sideLabel = sideProp ? sideLabelProp : "团队";
  const canonicalId = transcript?.agent.id ?? name;
  const shell = useSessionShell(canonicalId, Boolean(side));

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
  const runs = data.tree.data ?? [];
  const everyone = data.agents.data ?? [];
  const led = data.ledRuns.data ?? [];
  const view = deriveSessionViewState({ transcript, runs, led, everyone });
  const { latestErr } = view;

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
            toggle: shell.toggleDrawer,
            canShowRail: shell.canShowRail,
            railLabel: sideLabel,
          }}
        >
          <section
            className={`pane ca-chat ${shell.rail ? "with-rail" : ""} ${side ? `run-side ${workStyles.workPane}` : ""}`}
            ref={shell.measure}
            onPointerDownCapture={shell.focusPane}
            onFocusCapture={shell.focusPane}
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
              cancelTeamRun={data.cancelTeamRun}
              resumeOpen={data.resumeOpen}
              resumeData={data.resumeData}
              resumeError={data.resumeError}
              onToggleResume={data.toggleResume}
              onRenameAgent={data.actions.renameAgent}
              onCancelTurn={data.actions.cancelTurn}
              onInterruptTask={data.actions.interruptTask}
              onStopAgent={data.actions.stopAgent}
              onOpenGraph={shell.openGraph}
              extras={head}
            />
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
            <SessionRail
              paneRef={shell.paneRef}
              drawerRef={shell.drawerRef}
              rail={shell.rail}
              drawer={shell.drawer}
              side={side}
              sideLabel={sideLabel}
              onCloseDrawer={shell.closeDrawer}
            />
            <SessionDock
              name={agent.id}
              agent={agent}
              capabilities={capabilities}
              driver={transcript.driver}
              delivery={transcript.delivery}
              transcriptError={latestErr?.message}
              transcriptExit={latestErr?.exit}
              everyone={everyone}
              questions={data.questions}
              queued={view.queued}
              pendingPlans={view.pendingPlans}
              mates={view.mates}
              poisoned={view.poisoned}
              cite={cite}
              questionId={questionId}
              hasSide={Boolean(side)}
              narrow={shell.narrow}
              onPlanDone={data.reload}
              onUnarchive={data.actions.unarchiveAgent}
              onFocusComposer={shell.focusComposer}
              onNewChat={data.actions.selectWorkspace}
              onAnswerQuestion={data.actions.answerHumanItem}
              onDismissQuestion={data.actions.dismissHumanItem}
            />
          </section>
        </SideSlot.Provider>
      </ToolDetailContext.Provider>
    </CiteContext.Provider>
  );
}
