import { useEffect, useRef, useState } from "react";
import { useRunTree, useRunsLedBy } from "../../App";
import { view } from "../../activity";
import { api } from "../../api";
import { useAgents, useWorkGroupMembers } from "../../components";
import { useHubData } from "../../hub";
import { isRemoteNodeId, normalizeNodeOs, useNodePlugins, useNodes } from "../../nodes";
import { dismiss as dismissMessage, retry as retryMessage, useOutbox } from "../../outbox";
import { useQuestions } from "../../questions";
import { useSession, useToolCallDetail } from "../../session";
import { homeOf } from "../../workspace";
import { HISTORY_PAGE } from "./model";

/** Data subscriptions and hub mutation handlers for SessionPage. */
export function useSessionData(name: string) {
  const { transcript, error, reload, loadEarlier: fetchEarlier } = useSession(name, { page: HISTORY_PAGE });
  const tree = useRunTree();
  const agents = useAgents();
  const members = useWorkGroupMembers();
  const questions = useQuestions();
  const nodes = useNodes();
  const agentId = transcript?.agent.id;
  const plugins = useNodePlugins(transcript?.agent.node);
  const ledRuns = useRunsLedBy(agentId);
  const outgoing = useOutbox(agentId, transcript?.turns);
  const [resumeOpen, setResumeOpen] = useState(false);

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

  const agent = transcript?.agent;
  const isRemote = agent ? isRemoteNodeId(agent.node) : false;
  const remoteNode =
    agent && isRemote
      ? nodes.data?.find((n) => !n.local && (n.id === agent.node || n.name === agent.node))
      : undefined;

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
    isRemote,
    remoteNode,
    remoteOs: normalizeNodeOs(remoteNode?.os),
    homeDir: agent ? homeOf(agent) : "",
    plugins: plugins.data,
    resumeOpen,
    toggleResume: () => setResumeOpen((v) => !v),
    resumeData: resume.data,
    resumeError: resume.error,
    actions: {
      renameAgent: (nextName: string) => api.renameAgent(agentId!, nextName),
      cancelTurn: () => api.cancelAgent(agentId!),
      interruptTask: () => api.interruptExecution(agentId!).then(execution.reload),
      stopAgent: () => api.stopAgent(agentId!),
      unarchiveAgent: () => {
        void api.archiveAgent(agentId!, false);
      },
      sendMessageNow: (messageId: string) => api.sendMessageNow(agentId!, messageId),
      withdrawMessage: (messageId: string) => api.withdrawMessage(agentId!, messageId),
      retryOutbox: retryMessage,
      dismissOutbox: dismissMessage,
    },
  };
}
