import { useState, type ReactNode } from "react";
import { CiteContext } from "../../views/SessionMessage";
import { StopRunButton, TeamPanel } from "./RunSidePage";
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
import "../../views/sessiontools.css";

/**
 * A conversation with one agent. A work group page builds on this view by passing `head`,
 * `top`, `bottom`, `side`, and `rounds`.
 */
export function SessionPage({
  name,
  onClose,
  onClosePane,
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
  questionId?: string;
  focusMessageId?: string;
  focusSegment?: string;
  onClose?: () => void;
  onClosePane?: () => void;
  head?: HeaderExtras;
  top?: ReactNode;
  bottom?: ReactNode;
  side?: ReactNode;
  sideLabel?: string;
  rounds?: RoundMark[];
}) {
  const data = useSessionData(name);
  const [cite, setCite] = useState<{ n: number; text: string }>();

  const transcript = data.transcript;
  const teamIds = transcript?.team ?? [];
  const teamSide =
    transcript?.work_id && teamIds.length > 0 ? (
      <div className="ca-work-side">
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
  const shell = useSessionShell(name, Boolean(side));

  if (!transcript) {
    return (
      <SessionLoading
        name={name}
        error={data.error}
        agents={data.agents.data}
        members={data.members}
        head={head}
        onReload={data.reload}
        onClose={onClose ?? onClosePane}
      />
    );
  }

  const { agent, capabilities, turns, usage } = transcript;
  const runs = data.tree.data ?? [];
  const everyone = data.agents.data ?? [];
  const led = data.ledRuns.data ?? [];
  const view = deriveSessionViewState({ transcript, runs, led, everyone, head });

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
            narrow: !shell.rail,
            open: shell.drawer,
            toggle: shell.toggleDrawer,
            canShowRail: shell.canShowRail,
            railLabel: side ? sideLabel : "信息栏",
          }}
        >
          <section
            className={`pane ca-chat ${shell.rail ? "with-rail" : ""} ${side ? "run-side ca-work-pane" : ""}`}
            ref={shell.measure}
            onPointerDownCapture={shell.focusPane}
            onFocusCapture={shell.focusPane}
          >
            <SessionHeader
              agent={agent}
              homeDir={data.homeDir}
              capabilities={capabilities}
              usage={usage}
              driver={transcript.driver}
              execution={data.execution.data?.execution}
              remoteNode={data.remoteNode}
              remoteOs={data.remoteOs}
              isRemote={data.isRemote}
              stopRunAction={view.activeLedRun ? <StopRunButton run={view.activeLedRun} compact /> : undefined}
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
              onClose={onClose ?? onClosePane}
            />
            {head?.below}
            <SessionBody
              agent={agent}
              narrow={shell.narrow}
              led={led}
              execution={data.execution.data?.execution}
              live={view.live}
              turns={turns}
              hasMore={!!transcript.has_more}
              olderCount={Math.max(0, (transcript.total_turns ?? 0) - turns.length)}
              fetchEarlier={data.fetchEarlier}
              switches={transcript.switches ?? []}
              questionItems={data.questions.data?.items ?? []}
              everyone={everyone}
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
              agent={agent}
              plugins={data.plugins}
              turns={turns}
              tasks={view.tasks}
              led={led}
              everyone={everyone}
            />
            <SessionDock
              name={name}
              agent={agent}
              capabilities={capabilities}
              driver={transcript.driver}
              delivery={transcript.delivery}
              transcriptError={transcript.error}
              transcriptExit={transcript.exit}
              everyone={everyone}
              runs={runs}
              queued={view.queued}
              pendingPlans={view.pendingPlans}
              liveRuns={view.liveRuns}
              mates={view.mates}
              poisoned={view.poisoned}
              cite={cite}
              questionId={questionId}
              hasSide={Boolean(side)}
              hasOnClose={Boolean(onClose)}
              sidebarDocked={shell.sidebarDocked}
              narrow={shell.narrow}
              onPlanDone={data.reload}
              onUnarchive={data.actions.unarchiveAgent}
              onFocusComposer={shell.focusComposer}
            />
          </section>
        </SideSlot.Provider>
      </ToolDetailContext.Provider>
    </CiteContext.Provider>
  );
}
