import { useRef, useState, type KeyboardEvent } from "react";
import type { Agent } from "@bindings/Agent";
import { api, errorText } from "../../api";
import { ErrorBox, hueOf, useAgents } from "../../components";
import { upsertAgentInCache } from "../../hub";
import { t } from "../../lib/i18n";
import { isImeEvent } from "../../lib/ime";
import { accountOf, effortOf, speedOf } from "../../lib/models";
import { PERMISSION_OPTIONS, type PermissionChoice } from "../../lib/permission";
import { hubSubject } from "../../lib/perspective";
import { PRESETS } from "../../lib/policy";
import { useQuota } from "../../lib/quotaStore";
import { reasoningChoices, reasoningText } from "../../lib/reasoning";
import type { Choice } from "../../lib/team";
import { useHubPerspective } from "../../lib/usePerspective";
import { mentionsFor, useMention } from "../../mention";
import { sameChoice, useModelChoices } from "../../modelChoices";
import { selectNode, useNodePlugins, useNodes, useSelectedNode } from "../../nodes";
import { sendMessage } from "../../outbox";
import { permissionMenuItems } from "../../permissionPicks";
import { usePlatform } from "../../platform";
import { reasoningFooter } from "../../reasoningRows";
import { RemoteDirPicker } from "../../RemoteDirPicker";
import { replaceNavigate } from "../../router";
import { createAgentOn } from "../../teamAgents";
import "../../usage.css";
import { useAutoHeight } from "../../views/composer/autoHeight";
import { HomeWorkOptions } from "../../views/HomeWorkOptions";
import { selectWorkspace, useSelectedWorkspace, useWorkspaces, wsKey } from "../../workspace";
import styles from "./Home.module.css";
import { HomeComposer } from "./HomeComposer";
import { HomeHero } from "./HomeHero";
import { buildNodeMenuItems, buildPresetMenuItems, buildWorkspaceMenuItems, normalizeMachineOs } from "./homeMenus";
import {
  buildCreateRunPayload,
  buildStartChatPayload,
  buildWorkspaceList,
  firstUsableChoice,
  homeMissingNote,
  isUsableChoice,
  leadingModel,
  machineKeyOfAgent,
  matchSlashModel,
  resolveHomeReady,
  resolveManualPathLabels,
  resolveReasoning,
  resolveTeamSelection,
  resolveWorkspaceContext,
  type Lead,
} from "./model";
import { useHomeDraft } from "./useHomeDraft";
import { useHomePath } from "./useHomePath";
import { useHomePrefs } from "./useHomePrefs";

/**
 * Start page, quiet like Claude Code's: a greeting and one composer. Where (a workspace) and
 * who leads (a model) are chips in the composer. Picking a model is enough: the page creates
 * the Leader and the team on it, and the Leader recruits the rest itself.
 * Everything else waits behind the options button.
 */
export function HomePage() {
  const { layout, input, can } = usePlatform();
  const narrow = layout === "narrow";
  const touch = input === "touch";

  const agents = useAgents();
  const nodes = useNodes();
  const selectedNode = useSelectedNode();
  const remoteNodes = (nodes.data ?? []).filter((n) => !n.local);
  const localNode = (nodes.data ?? []).find((n) => n.local);
  const activeRemote = selectedNode
    ? remoteNodes.find((n) => n.id === selectedNode || n.name === selectedNode)
    : undefined;
  const activeNodeId = activeRemote?.id ?? "";
  const isRemoteNode = !!activeRemote;
  const plugins = useNodePlugins(activeNodeId);
  const scope = useSelectedWorkspace();
  const { list: all } = useWorkspaces();

  const targetMachineKey = activeNodeId || "centre";
  const everyone = (agents.data ?? []).filter((a) => !a.archived_at && machineKeyOfAgent(a) === targetMachineKey);
  const list = buildWorkspaceList({ all, machineAgents: everyone, isRemoteNode });
  const pathState = useHomePath({ list, wsKey, selectWorkspace });
  const { folder, setFolder, pathEntry, setPathEntry, dirPickerOpen, setDirPickerOpen, manualPath, setManualPath, applySelectedDir, useManualPath, pickRemoteDir, resetPathForNode } = pathState;
  const { current, fallbackScopePath, cwd, wsLabel } = resolveWorkspaceContext({ list, scope, folder });

  const perspective = useHubPerspective();
  const manualOnly = perspective.remote || isRemoteNode;
  const prefs = useHomePrefs(isRemoteNode);
  const { mode, setMode, chatPick, setChatPick, picked, chooseLead, effortPick, setEffort, speedPick, setSpeed, preset, setPreset, teamPick, setTeam, modelOpenSignal, openModelMenu } = prefs;

  const here = everyone.filter((a) => !cwd || wsKey(a.cwd) === wsKey(cwd));
  const [chatPerm, setChatPerm] = useState<PermissionChoice>();
  const [workPerm, setWorkPerm] = useState<PermissionChoice>();
  const [options, setOptions] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const { request, setRequest, draftNote, files, clearDraft, uploads } = useHomeDraft(setError);
  const ref = useRef<HTMLTextAreaElement>(null);

  const { offered, modelMenu, choiceLabel, chipLabel } = useModelChoices(plugins.data, narrow);
  const quota = useQuota();
  const [chatWorktree, setChatWorktree] = useState(false);

  const quotaAccounts = !isRemoteNode && quota.data ? quota.data.accounts : undefined;
  const fallbackChoice = firstUsableChoice(offered, quotaAccounts);
  const lead: Lead | undefined = picked && isUsableChoice(picked, offered, quotaAccounts) ? picked : fallbackChoice;
  const chatModel: Choice | undefined = chatPick && isUsableChoice(chatPick, offered, quotaAccounts) ? chatPick : fallbackChoice;
  const ready = resolveHomeReady({ busy, request, mode, chatModel, lead, where: cwd });

  const { effortOn, effort, speedOn, speed, activeChoice, activePlugin } = resolveReasoning({
    plugins: plugins.data,
    mode,
    chatModel,
    lead,
    effortPick,
    speedPick,
  });
  const chatPermission: PermissionChoice = chatPerm ?? null;
  const { defaults, team } = resolveTeamSelection({
    teamPick,
    activeChoice,
    plugins: plugins.data,
    offered,
    quotaAccounts,
  });

  async function withReasoning(agent: Agent, nextEffort: string | undefined, nextSpeed: string | undefined): Promise<Agent> {
    const newEffort = nextEffort && effortOf(agent.config) !== nextEffort ? nextEffort : undefined;
    const newSpeed = nextSpeed && speedOf(agent.config) !== nextSpeed ? nextSpeed : undefined;
    if (!newEffort && !newSpeed) return agent;
    const updated = await api.setModel(agent.id, agent.model, newEffort, newSpeed);
    upsertAgentInCache(updated);
    return updated;
  }

  useAutoHeight(ref, 320, [request]);

  async function agentFor(
    role: "planner" | "worker",
    choice: Choice,
    dir: string,
    agentEffort?: string,
    reuse = true,
    permission?: PermissionChoice,
    agentSpeed?: string,
  ): Promise<Agent> {
    const { plugin, model, account } = choice;
    const found = reuse && everyone.find((a) => a.role === role && a.plugin === plugin && a.model === model && accountOf(a) === account && wsKey(a.cwd) === wsKey(dir));
    if (found) return withReasoning(found, agentEffort, agentSpeed);
    const created = await createAgentOn(role, choice, dir, agentEffort, permission, agentSpeed);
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
        isRemoteNode,
        chatWorktree,
        activeRemoteId: activeRemote?.id,
      });
      const agent = await api.createAgent(payload);
      upsertAgentInCache(agent);
      void sendMessage(agent.id, text, { attachments: uploads() }).catch(() => {});
      clearDraft();
      replaceNavigate("s", agent.id);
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
      const planner = await agentFor("planner", lead, cwd, effort, false, undefined, speed);
      const mates: Agent[] = [];
      for (const m of team) mates.push(await agentFor("worker", m, cwd, m.effort || undefined, false, workPerm ?? null, m.speed || undefined));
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
      replaceNavigate("runs", run.id);
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  }

  function onKey(e: KeyboardEvent<HTMLTextAreaElement>) {
    if (isImeEvent(e)) return;
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      void submit();
    }
  }

  const pickFolder = can.pickFolder ? window.crossagents?.pickFolder : undefined;

  const centreLabel = localNode?.hostname || hubSubject(perspective);
  const browseTargetNode = isRemoteNode ? activeRemote.id : "local";
  const browseTargetLabel = isRemoteNode ? activeRemote.name : centreLabel;
  const browseTargetOs = isRemoteNode ? activeRemote.os : localNode?.os;
  const browseInitialPath = folder ?? current?.path ?? (isRemoteNode ? activeRemote.default_cwd : "");

  const wsItems = buildWorkspaceMenuItems({
    mode,
    list,
    folder,
    currentKey: current?.key,
    manualOnly,
    isRemoteNode,
    activeRemote,
    browseTargetLabel,
    canPickLocalFolder: !!pickFolder,
    onClearWorkspace: () => {
      setFolder(undefined);
      selectWorkspace("");
    },
    onSelectWorkspaceKey: (key) => {
      setFolder(undefined);
      selectWorkspace(key);
    },
    onOpenDirPicker: () => setDirPickerOpen(true),
    onOpenPathEntry: () => {
      if (!manualPath && isRemoteNode && activeRemote.default_cwd) setManualPath(activeRemote.default_cwd);
      setPathEntry(true);
    },
    onPickLocalFolder: () => {
      void pickFolder?.().then((dir) => {
        if (dir) applySelectedDir(dir);
      });
    },
  });

  const nodeItems = buildNodeMenuItems({
    remoteNodes,
    localNode,
    centreLabel,
    isRemoteNode,
    activeNodeId,
    onSelectNode: (nextNodeId) => {
      selectNode(nextNodeId);
      resetPathForNode();
    },
  });

  const presetNow = PRESETS.find((p) => p.key === preset) ?? PRESETS[0];
  const presetItems = buildPresetMenuItems(preset, setPreset);
  const chatPermNow = PERMISSION_OPTIONS.find((o) => o.value === chatPermission) ?? PERMISSION_OPTIONS[0];
  const chatPermItems = permissionMenuItems({
    value: chatPermission,
    onChange: setChatPerm,
    plugin: chatModel?.plugin,
    header: t("home.permission"),
  });

  const leadItems = modelMenu((c) => sameChoice(lead, c), chooseLead);
  const chatItems = modelMenu((c) => sameChoice(chatModel, c), setChatPick);
  const choices = reasoningChoices(activePlugin, activeChoice?.model);
  const pickVariant = (model: string) => {
    if (!activeChoice) return;
    const next = { ...activeChoice, model };
    if (mode === "chat") setChatPick(next);
    else chooseLead(next);
  };
  const reasoning = reasoningText(choices, { model: activeChoice?.model, effort: effortOn, speed: speedOn });
  const effortFooter = reasoningFooter(choices, {
    model: activeChoice?.model,
    effort: effortOn,
    speed: speedOn,
    onEffort: setEffort,
    onSpeed: setSpeed,
    onVariant: pickVariant,
  });

  const mention = useMention(
    ref,
    setRequest,
    mentionsFor(cwd ? here.filter((a) => !a.config || !(a.config as Record<string, unknown>).spawned_by_agent) : [], offered),
  );
  const missing = homeMissingNote({
    agentsLoaded: !!agents.data,
    pluginsLoaded: !!plugins.data,
    isRemoteNode,
    activeRemote,
    offeredLength: offered.length,
    noModelsText: t("home.noModels"),
  });

  const dirPicker = dirPickerOpen ? (
    <RemoteDirPicker
      node={browseTargetNode}
      label={browseTargetLabel}
      os={browseTargetOs}
      initialPath={browseInitialPath}
      onSelect={pickRemoteDir}
      onClose={() => setDirPickerOpen(false)}
    />
  ) : null;
  const manualLabels = resolveManualPathLabels({
    isRemoteNode,
    activeRemoteName: activeRemote?.name,
    activeRemoteDefaultCwd: activeRemote?.default_cwd,
    hubLabel: hubSubject(perspective),
  });

  return (
    <div className={`page ca-home-page ${styles.page}`}>
      <div className={`page-inner home ca-home ${styles.home}`}>
        <HomeHero greeting={t("home.greeting")} />
        <HomeComposer
          narrow={narrow}
          touch={touch}
          mode={mode}
          onModeChange={setMode}
          isRemoteNode={isRemoteNode}
          request={request}
          onRequestChange={setRequest}
          textareaRef={ref}
          onKeyDown={(e) => mention.onKeyDown(e) || onKey(e)}
          onSyncMention={mention.sync}
          mentionMenu={mention.menu}
          heldFiles={files.held}
          onRemoveFile={files.remove}
          onPaste={files.onPaste}
          onDrop={files.onDrop}
          onDragOver={files.onDragOver}
          filesPicker={files.picker}
          draftNote={draftNote}
          pathEntry={pathEntry}
          manualPath={manualPath}
          onManualPathChange={setManualPath}
          onUseManualPath={useManualPath}
          onOpenDirPicker={() => setDirPickerOpen(true)}
          onClosePathEntry={() => setPathEntry(false)}
          manualPathPlaceholder={manualLabels.placeholder}
          manualPathAriaLabel={manualLabels.ariaLabel}
          dirPicker={dirPicker}
          chatModel={chatModel}
          lead={lead}
          chatItems={chatItems}
          leadItems={leadItems}
          chipLabel={chipLabel}
          choiceLabel={choiceLabel}
          reasoning={reasoning}
          reasoningTitle={reasoning ? ` · ${reasoning}` : ""}
          effortFooter={effortFooter}
          modelOpenSignal={modelOpenSignal}
          wsItems={wsItems}
          wsLabel={wsLabel}
          wsDotClass={wsLabel ? `ws-dot av-${hueOf(wsKey(folder ?? current?.path ?? fallbackScopePath ?? ""))}` : undefined}
          wsTitle={folder ?? current?.path ?? (mode === "chat" ? t("home.noProjectHint") : "团队在这个项目里做")}
          nodeItems={nodeItems}
          nodeLabel={isRemoteNode ? activeRemote.name : centreLabel}
          nodeTitle={`执行机器：${isRemoteNode ? `${activeRemote.name}（${activeRemote.os}）` : `${centreLabel}（当前主机）`}`}
          nodeOs={normalizeMachineOs(isRemoteNode ? activeRemote.os : localNode?.os)}
          chatPermLabel={chatPermNow.short}
          chatPermTitle={`${t("home.permission")} · ${chatPermNow.label}：${chatPermNow.hint}`}
          chatPermItems={chatPermItems}
          showWorktreeToggle={mode === "chat" && !isRemoteNode && !!cwd}
          chatWorktree={chatWorktree}
          onChatWorktreeChange={setChatWorktree}
          presetLabel={presetNow.label}
          presetTitle={`托管 · ${presetNow.hint}`}
          presetItems={presetItems}
          options={options}
          onToggleOptions={() => setOptions(!options)}
          ready={ready}
          onSubmit={() => void submit()}
        />
        <div className="home-note">{missing ? <span>{missing}</span> : null}</div>
        {options && mode === "run" && (
          <HomeWorkOptions
            plugins={plugins.data}
            permission={workPerm ?? null}
            onPermission={setWorkPerm}
            team={team}
            fallback={defaults[0]}
            onTeam={setTeam}
          />
        )}
        {error && (
          <div className={styles.errorWrap}>
            <ErrorBox error={error} />
          </div>
        )}
      </div>
    </div>
  );
}
