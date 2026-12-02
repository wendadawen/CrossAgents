import type { RefObject } from "react";
import type { Agent } from "@bindings/Agent";
import type { PluginInfo } from "@bindings/PluginInfo";
import { t } from "../../lib/i18n";
import { PERMISSION_OPTIONS, type PermissionChoice } from "../../lib/permission";
import { PRESETS, type Preset } from "../../lib/policy";
import { reasoningChoices, reasoningText } from "../../lib/reasoning";
import type { Choice } from "../../lib/team";
import { selectWorkspace } from "../../state/workspace";
import type { MenuItem } from "../../ui/Menu";
import { mentionsFor, useMention } from "../../views/widgets/mention";
import { permissionMenuItems } from "../../views/widgets/permissionPicks";
import { reasoningFooter } from "../../views/widgets/reasoningRows";
import { buildPresetMenuItems, buildWorkspaceMenuItems, wsDotClass } from "./homeMenus";
import type { Lead, WorkspaceOption } from "./model";

export function useHomeMenus(opts: {
  mode: "chat" | "run";
  offered: PluginInfo[];
  modelMenu: (selected: (choice: Choice) => boolean, onPick: (choice: Choice) => void) => MenuItem[];
  sameChoice: (a: Choice | undefined, b: Choice) => boolean;
  list: WorkspaceOption[];
  folder: string | undefined;
  setFolder: (v: string | undefined) => void;
  current: WorkspaceOption | undefined;
  fallbackScopePath: string | undefined;
  cwd: string | undefined;
  here: Agent[];
  browseTargetLabel: string;
  setDirPickerOpen: (v: boolean) => void;
  setPathEntry: (v: boolean) => void;
  preset: Preset;
  setPreset: (p: Preset) => void;
  chatPermission: PermissionChoice;
  setChatPerm: (p: PermissionChoice) => void;
  lead: Lead | undefined;
  chooseLead: (c: Choice) => void;
  chatModel: Choice | undefined;
  setChatPick: (c: Choice) => void;
  activeChoice: Choice | undefined;
  activePlugin: PluginInfo | undefined;
  effortOn: string;
  speedOn: string;
  setEffort: (v: string) => void;
  setSpeed: (v: string) => void;
  textareaRef: RefObject<HTMLTextAreaElement | null>;
  setRequest: (updater: string | ((prev: string) => string)) => void;
}) {
  const {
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
  } = opts;

  const wsItems = buildWorkspaceMenuItems({
    mode,
    list,
    folder,
    currentKey: current?.key,
    browseTargetLabel,
    onClearWorkspace: () => {
      setFolder(undefined);
      selectWorkspace("");
    },
    onSelectWorkspaceKey: (key) => {
      setFolder(undefined);
      selectWorkspace(key);
    },
    onOpenDirPicker: () => setDirPickerOpen(true),
    onOpenPathEntry: () => setPathEntry(true),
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
    textareaRef,
    setRequest,
    mentionsFor(cwd ? here.filter((a) => !a.config || !(a.config as Record<string, unknown>).spawned_by_agent) : [], offered),
  );

  return {
    wsItems,
    wsDot: wsDotClass(folder ?? current?.path ?? fallbackScopePath ?? ""),
    presetNow,
    presetItems,
    chatPermNow,
    chatPermItems,
    leadItems,
    chatItems,
    reasoning,
    effortFooter,
    mention,
  };
}
