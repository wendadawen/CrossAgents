import { useRef, useState } from "react";
import { useQuota } from "../../lib/quotaStore";
import { useAgents } from "../../state/agents";
import { useHubInfo, usePlugins } from "../../state/hub";
import { useSelectedWorkspace, useWorkspaces } from "../../state/workspace";
import { sameChoice, useModelChoices } from "../../views/widgets/modelChoices";
import {
  firstUsableChoice,
  homeMissingNote,
  isUsableChoice,
  resolveHomeReady,
  resolveManualPathLabels,
  resolveReasoning,
  resolveTeamSelection,
} from "./choiceModel";
import { buildWorkspaceList, resolveWorkspaceContext, type Lead } from "./model";
import { useHomeDraft } from "./useHomeDraft";
import { useHomeMenus } from "./useHomeMenus";
import { sameWorkspacePath, useHomePath } from "./useHomePath";
import { useHomePrefs } from "./useHomePrefs";
import { useHomeSubmit } from "./useHomeSubmit";

export function useHomeController(opts: {
  narrow: boolean;
  noModelsText: string;
  onChatCreated: (agentId: string) => void;
  onRunCreated: (workId: string | undefined, runId: string, plannerId: string) => void;
}) {
  const { narrow, noModelsText, onChatCreated, onRunCreated } = opts;
  const agents = useAgents();
  const hubInfo = useHubInfo();
  const plugins = usePlugins();
  const scope = useSelectedWorkspace();
  const { list: all } = useWorkspaces();

  const everyone = (agents.data ?? []).filter((a) => !a.archived_at);
  const list = buildWorkspaceList({ all, agents: everyone });
  const pathState = useHomePath({ scope, list });
  const { folder, setFolder, pathEntry, setPathEntry, dirPickerOpen, setDirPickerOpen, manualPath, setManualPath, useManualPath, pickRemoteDir } = pathState;
  const { current, fallbackScopePath, cwd, wsLabel } = resolveWorkspaceContext({ list, scope, folder });

  const prefs = useHomePrefs();
  const { mode, setMode, chatPick, setChatPick, picked, chooseLead, effortPick, setEffort, speedPick, setSpeed, preset, setPreset, teamPick, setTeam, modelOpenSignal, openModelMenu } = prefs;

  const here = everyone.filter((a) => !cwd || sameWorkspacePath(a.cwd, cwd));
  type Perm = Parameters<typeof useHomeMenus>[0]["chatPermission"];
  const [chatPerm, setChatPerm] = useState<Perm>();
  const [workPerm, setWorkPerm] = useState<Perm>();
  const [options, setOptions] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const { request, setRequest, draftNote, files, clearDraft, uploads, deliverInitialChat } = useHomeDraft(setError);
  const textareaRef = useRef<HTMLTextAreaElement>(null);

  const { offered, modelMenu, choiceLabel, chipLabel } = useModelChoices(plugins.data, narrow);
  const quota = useQuota();
  const [chatWorktree, setChatWorktree] = useState(false);

  const browseTargetLabel = hubInfo.data?.machine?.hostname || "主机";
  const browseTargetOs = hubInfo.data?.machine?.os;
  const browseInitialPath = folder ?? current?.path ?? "";
  const manualLabels = resolveManualPathLabels(browseTargetLabel);

  const quotaAccounts = quota.data?.accounts;
  const fallbackChoice = firstUsableChoice(offered, quotaAccounts);
  const lead: Lead | undefined = picked && isUsableChoice(picked, offered, quotaAccounts) ? picked : fallbackChoice;
  const chatModel = chatPick && isUsableChoice(chatPick, offered, quotaAccounts) ? chatPick : fallbackChoice;
  const ready = resolveHomeReady({ busy, request, mode, chatModel, lead, where: cwd });

  const { effortOn, effort, speedOn, speed, activeChoice, activePlugin } = resolveReasoning({
    plugins: plugins.data,
    mode,
    chatModel,
    lead,
    effortPick,
    speedPick,
  });
  const chatPermission: Perm = chatPerm ?? null;
  const { defaults, team } = resolveTeamSelection({
    teamPick,
    activeChoice,
    plugins: plugins.data,
    offered,
    quotaAccounts,
  });

  const menus = useHomeMenus({
    mode,
    offered,
    modelMenu,
    sameChoice,
    list,
    folder,
    setFolder,
    current,
    fallbackScopePath,
    cwd,
    here,
    browseTargetLabel,
    setDirPickerOpen,
    setPathEntry,
    preset,
    setPreset,
    chatPermission,
    setChatPerm,
    lead,
    chooseLead,
    chatModel,
    setChatPick,
    activeChoice,
    activePlugin,
    effortOn,
    speedOn,
    setEffort,
    setSpeed,
    textareaRef,
    setRequest,
  });

  const { submit, onKey } = useHomeSubmit({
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
    workPermission: workPerm ?? null,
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
  });

  const missing = homeMissingNote({
    agentsLoaded: !!agents.data,
    pluginsLoaded: !!plugins.data,
    offeredLength: offered.length,
    noModelsText,
  });

  return {
    pluginsData: plugins.data,
    mode,
    setMode,
    request,
    setRequest,
    textareaRef,
    onKey,
    files,
    draftNote,
    pathEntry,
    setPathEntry,
    manualPath,
    setManualPath,
    useManualPath,
    dirPickerOpen,
    setDirPickerOpen,
    browseTargetLabel,
    browseTargetOs,
    browseInitialPath,
    pickRemoteDir,
    manualLabels,
    chatModel,
    lead,
    choiceLabel,
    chipLabel,
    wsLabel,
    folder,
    current,
    fallbackScopePath,
    cwd,
    modelOpenSignal,
    showWorktreeToggle: mode === "chat" && !!cwd,
    chatWorktree,
    setChatWorktree,
    options,
    setOptions,
    ready,
    submit,
    workPerm,
    setWorkPerm,
    team,
    defaults,
    setTeam,
    error,
    missing,
    ...menus,
  };
}
