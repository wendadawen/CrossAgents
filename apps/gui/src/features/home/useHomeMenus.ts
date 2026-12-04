import { useState, type RefObject } from "react";
import type { Agent } from "@bindings/Agent";
import type { DeviceOs } from "@bindings/DeviceOs";
import type { PluginInfo } from "@bindings/PluginInfo";
import { t } from "../../lib/i18n";
import { PERMISSION_OPTIONS, type PermissionChoice } from "../../lib/permission";
import { permissionCapabilities } from "../../lib/permissionCapabilities";
import { PRESETS, type Preset } from "../../lib/policy";
import { reasoningChoices, reasoningText } from "../../lib/reasoning";
import type { Choice, Member } from "../../lib/team";
import type { MenuItem } from "../../ui/Menu";
import { mentionsFor, useMention } from "../../ui/MentionMenu";
import { permissionMenuItems } from "../../ui/PermissionPicks";
import { reasoningFooter } from "../../ui/ReasoningRows";
import { buildPresetMenuItems, buildWorkspaceMenuItems, wsDotClass } from "./homeMenus";
import type { Lead, WorkspaceOption } from "./model";

export function useHomeMenus(opts: {
  mode: "chat" | "run";
  offered: PluginInfo[];
  modelMenu: (selected: (choice: Choice) => boolean, onPick: (choice: Choice) => void) => MenuItem[];
  sameChoice: (a: Choice | undefined, b: Choice) => boolean;
  list: WorkspaceOption[];
  folder: string | undefined;
  onSelectWorkspace: (key: string) => void;
  current: WorkspaceOption | undefined;
  fallbackScopePath: string | undefined;
  cwd: string | undefined;
  here: Agent[];
  browseTargetLabel: string;
  setDirPickerOpen: (v: boolean) => void;
  setPathEntry: (v: boolean) => void;
  preset: Preset;
  setPreset: (p: Preset) => void;
  hostOs: DeviceOs | undefined;
  plugins: readonly PluginInfo[] | undefined;
  team: readonly Member[];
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
    onSelectWorkspace,
    current,
    fallbackScopePath,
    browseTargetLabel,
    setDirPickerOpen,
    setPathEntry,
    preset,
    setPreset,
    hostOs,
    plugins,
    team,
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
    onClearWorkspace: () => onSelectWorkspace(""),
    onSelectWorkspaceKey: onSelectWorkspace,
    onOpenDirPicker: () => setDirPickerOpen(true),
    onOpenPathEntry: () => setPathEntry(true),
  });

  const presetNow = PRESETS.find((p) => p.key === preset) ?? PRESETS[0];
  const presetItems = buildPresetMenuItems(preset, setPreset);

  const [chatPermission, setChatPermission] = useState<PermissionChoice>(null);
  const [workPermission, setWorkPermission] = useState<PermissionChoice>(null);
  const chatPermissionCapabilities = permissionCapabilities({
    hostOs,
    cursorNative: plugins?.find((plugin) => plugin.name === chatModel?.plugin)?.driver === "cursor-native",
    cursorPlugin: chatModel?.plugin === "cursor",
  });
  const workPermissionCapabilities = permissionCapabilities({
    hostOs,
    cursorNative: team.some((member) => plugins?.some(
      (plugin) => plugin.name === member.plugin && plugin.driver === "cursor-native",
    )),
    cursorPlugin: team.some((member) => member.plugin === "cursor"),
  });
  const chatPermNow = PERMISSION_OPTIONS.find((o) => o.value === chatPermission) ?? PERMISSION_OPTIONS[0];
  const chatPermItems = permissionMenuItems({
    value: chatPermission,
    onChange: setChatPermission,
    capabilities: chatPermissionCapabilities,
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
    mentionsFor([], offered),
  );

  return {
    wsItems,
    wsDot: wsDotClass(folder ?? current?.path ?? fallbackScopePath ?? ""),
    presetNow,
    presetItems,
    chatPermission,
    chatPermNow,
    chatPermItems,
    workPermission,
    workPermissionCapabilities,
    setWorkPermission,
    leadItems,
    chatItems,
    reasoning,
    effortFooter,
    mention,
  };
}
