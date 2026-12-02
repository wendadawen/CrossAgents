import { type KeyboardEvent } from "react";
import type { Agent } from "@bindings/Agent";
import type { PluginInfo } from "@bindings/PluginInfo";
import { api, errorText } from "../../api";
import { isImeEvent } from "../../lib/ime";
import { accountOf, effortOf, speedOf } from "../../lib/models";
import type { PermissionChoice } from "../../lib/permission";
import type { Preset } from "../../lib/policy";
import type { Choice, Member } from "../../lib/team";
import { upsertAgentInCache } from "../../state/hub";
import { sendMessage } from "../../state/outbox";
import { createAgentOn } from "../../state/teamAgents";
import { buildCreateRunPayload, buildStartChatPayload, leadingModel, matchSlashModel } from "./choiceModel";
import type { Lead } from "./model";
import { sameWorkspacePath } from "./useHomePath";

export function useHomeSubmit(opts: {
  mode: "chat" | "run";
  ready: boolean;
  request: string;
  setRequest: (v: string) => void;
  everyone: Agent[];
  offered: PluginInfo[];
  chatModel: Choice | undefined;
  lead: Lead | undefined;
  team: Member[];
  cwd: string | undefined;
  effort: string | undefined;
  speed: string | undefined;
  chatPermission: PermissionChoice;
  chatWorktree: boolean;
  workPermission: PermissionChoice;
  preset: Preset;
  uploads: () => { name: string; mime: string; data: string }[];
  clearDraft: () => void;
  deliverInitialChat: (opts: {
    send: () => Promise<void>;
    onSuccess: () => void;
    onFailure?: () => void | Promise<void>;
  }) => Promise<void>;
  setChatPick: (c: Choice) => void;
  openModelMenu: () => void;
  setBusy: (b: boolean) => void;
  setError: (e: string | undefined) => void;
  onChatCreated: (agentId: string) => void;
  onRunCreated: (workId: string | undefined, runId: string, plannerId: string) => void;
}) {
  const {
    mode,
    ready,
    request,
    setRequest,
    everyone,
    offered,
    chatModel,
    lead,
    team,
    cwd,
    effort,
    speed,
    chatPermission,
    chatWorktree,
    workPermission,
    preset,
    uploads,
    clearDraft,
    deliverInitialChat,
    setChatPick,
    openModelMenu,
    setBusy,
    setError,
    onChatCreated,
    onRunCreated,
  } = opts;

  async function withReasoning(agent: Agent, nextEffort: string | undefined, nextSpeed: string | undefined): Promise<Agent> {
    const newEffort = nextEffort && effortOf(agent.config) !== nextEffort ? nextEffort : undefined;
    const newSpeed = nextSpeed && speedOf(agent.config) !== nextSpeed ? nextSpeed : undefined;
    if (!newEffort && !newSpeed) return agent;
    const updated = await api.setModel(agent.id, agent.model, newEffort, newSpeed);
    upsertAgentInCache(updated);
    return updated;
  }

  async function agentFor(
    choice: Choice,
    dir: string,
    agentEffort?: string,
    reuse = true,
    permission?: PermissionChoice,
    agentSpeed?: string,
  ): Promise<Agent> {
    const { plugin, model, account } = choice;
    const found = reuse && everyone.find((a) => a.plugin === plugin && a.model === model && accountOf(a) === account && sameWorkspacePath(a.cwd, dir));
    if (found) return withReasoning(found, agentEffort, agentSpeed);
    const created = await createAgentOn(choice, dir, agentEffort, permission, agentSpeed);
    upsertAgentInCache(created);
    return created;
  }

  async function startChat() {
    if (!ready) return;
    setBusy(true);
    setError(undefined);
    try {
      const typed = request.trim();
      const slash = matchSlashModel(typed, offered, chatModel);
      if (slash) {
        if (slash.kind === "open") {
          setRequest("");
          openModelMenu();
        } else if (slash.kind === "pick") {
          setChatPick(slash.choice);
          setRequest("");
        } else {
          setError(`找不到匹配「${slash.query}」的模型`);
        }
        return;
      }
      if (!chatModel) return;
      const directed = leadingModel(typed, offered, chatModel);
      const choice = directed?.choice ?? chatModel;
      const text = directed?.rest || typed;
      const sameModel = !directed || (directed.choice.plugin === chatModel.plugin && directed.choice.model === chatModel.model);
      const payload = buildStartChatPayload({
        choice,
        text,
        cwd,
        effort: directed && directed.choice.plugin !== chatModel.plugin ? undefined : effort,
        speed: sameModel ? speed : undefined,
        chatPermission,
        chatWorktree,
      });
      const agent = await api.createAgent(payload);
      await deliverInitialChat({
        send: async () => {
          await sendMessage(agent.id, text, { attachments: uploads(), takeBack: true });
        },
        onSuccess: () => {
          upsertAgentInCache(agent);
          clearDraft();
          onChatCreated(agent.id);
        },
        onFailure: async () => {
          await api.deleteAgent(agent.id);
        },
      });
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  }

  async function submit() {
    if (mode === "chat") return startChat();
    if (!ready || !lead || !cwd || !team.length) return;
    setBusy(true);
    setError(undefined);
    try {
      const planner = await agentFor(lead, cwd, effort, false, undefined, speed);
      const mates: Agent[] = [];
      for (const m of team) mates.push(await agentFor(m, cwd, m.effort || undefined, false, workPermission, m.speed || undefined));
      const run = await api.createRun(
        buildCreateRunPayload({
          request,
          plannerId: planner.id,
          teamIds: mates.map((a) => a.id),
          attachments: uploads(),
          preset,
        }),
      );
      clearDraft();
      onRunCreated(run.work_id ?? undefined, run.id, run.planner);
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  }

  const onKey = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (isImeEvent(e)) return;
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      void submit();
    }
  };

  return { submit, onKey };
}
