import { useEffect, useRef, useState } from "react";
import type { Run } from "@bindings/Run";
import { stopProjectRun, useRunTree, useRunsLedBy, useStoppingRun } from "../../state/runTree";
import { isRunActive } from "../../lib/taskState";
import { view } from "../../state/activity";
import { api } from "../../api";
import type { SessionTitle } from "../../lib/sessionTitle";
import { saveSessionTitle } from "../../state/sessionTitle";
import { useAgents, useWorkGroupMembers } from "../../state/agents";
import { useHubData } from "../../state/hub";
import { dismiss as dismissMessage, retry as retryMessage, useOutbox } from "../../state/outbox";
import { selectWorkspace } from "../../state/workspace";
import { answerHumanItem, dismissHumanItem, useQuestions } from "../../state/humanItems";
import { useSession, useToolCallDetail } from "../../state/session";
import { HISTORY_PAGE } from "./model";

/** Data subscriptions and hub mutation handlers for SessionPage. */
export function useSessionData(name: string, activeRun?: Run, onRunStopped?: () => void) {
  const { transcript, error, reload, loadEarlier: fetchEarlier } = useSession(name, { page: HISTORY_PAGE });
  const tree = useRunTree();
  const agents = useAgents();
  const members = useWorkGroupMembers();
  const questions = useQuestions();
  const agentId = transcript?.agent.id;
  const ledRuns = useRunsLedBy(agentId);
  const outgoing = useOutbox(agentId, transcript);
  const [resumeOpen, setResumeOpen] = useState(false);
  const runs = tree.data ?? [];
  const led = ledRuns.data ?? [];
  const targetRun =
    (activeRun && isRunActive(activeRun.status) ? activeRun : undefined) ??
    (agentId
      ? (runs.find((d) => d.run.planner === agentId && isRunActive(d.run.status))?.run ??
        led.find((d) => isRunActive(d.run.status))?.run)
      : undefined);
  const stoppingRun = useStoppingRun(targetRun?.id);

  const execRunIdRef = useRef<string | undefined>(undefined);
  const execution = useHubData(
    () => (agentId ? api.agentExecution(agentId) : Promise.resolve(null)),
    [agentId],
    (e) => {
      if (!agentId) return false;
      switch (e.type) {
        case "agent.updated":
          return e.data.agent.id === agentId;
        case "agent.status_changed":
        case "agent.segment_started":
        case "agent.segment_ended":
          return e.data.id === agentId;
        case "task.status_changed":
          return e.data.assignee === agentId || e.data.run_id === execRunIdRef.current;
        case "task.handed_off":
          return e.data.handoff.from === agentId || e.data.handoff.to === agentId || e.data.run_id === execRunIdRef.current;
        case "run.status_changed":
          return e.data.id === execRunIdRef.current;
        default:
          return false;
      }
    },
  );
  execRunIdRef.current = execution.data?.execution?.run_id;

  const resume = useHubData(
    () => (agentId && resumeOpen ? api.resumeCommand(agentId) : Promise.resolve(null)),
    [agentId, resumeOpen],
    (e) =>
      Boolean(
        agentId &&
          resumeOpen &&
          ((e.type === "agent.updated" && e.data.agent.id === agentId) ||
            (e.type === "agent.status_changed" && e.data.id === agentId)),
      ),
  );

  useEffect(() => (agentId ? view(agentId) : undefined), [agentId]);
  useEffect(() => setResumeOpen(false), [agentId]);

  return {
    transcript,
    error,
    reload,
    fetchEarlier,
    tree,
    agents,
    members,
    questions,
    ledRuns,
    execution,
    outgoing,
    useToolCallDetail,
    cancelTeamRun: targetRun
      ? {
          stopping: stoppingRun,
          onPick: async () => {
            await stopProjectRun(targetRun.id);
            onRunStopped?.();
          },
        }
      : undefined,
    resumeOpen,
    toggleResume: () => setResumeOpen((v) => !v),
    resumeData: resume.data,
    resumeError: resume.error,
    actions: {
      renameTitle: async (title: SessionTitle, draft: string) => {
        await saveSessionTitle(title, draft);
        agents.reload();
      },
      cancelTurn: () => api.cancelAgent(agentId!),
      interruptTask: () => api.interruptExecution(agentId!).then(execution.reload),
      stopAgent: () => api.stopAgent(agentId!),
      unarchiveAgent: () => api.archiveAgent(agentId!, false),
      sendMessageNow: (messageId: string) => api.sendMessageNow(agentId!, messageId),
      withdrawMessage: (messageId: string) => api.withdrawMessage(agentId!, messageId),
      retryOutbox: retryMessage,
      dismissOutbox: dismissMessage,
      selectWorkspace,
      answerHumanItem,
      dismissHumanItem,
    },
  };
}
