import { t } from "../../lib/i18n";
import { PRESETS, type Preset } from "../../lib/policy";
import { hueOf } from "../../lib/text";
import type { MenuItem } from "../../menu";
import { Icon } from "../../ui";
import type { Mode, WorkspaceOption } from "./model";

export const wsDotClass = (key: string) => `ws-dot av-${hueOf(key)}`;

export function buildWorkspaceMenuItems(input: {
  mode: Mode;
  list: readonly WorkspaceOption[];
  folder?: string;
  currentKey?: string;
  manualOnly: boolean;
  browseTargetLabel: string;
  canPickLocalFolder: boolean;
  onClearWorkspace: () => void;
  onSelectWorkspaceKey: (key: string) => void;
  onOpenDirPicker: () => void;
  onOpenPathEntry: () => void;
  onPickLocalFolder: () => void;
}): MenuItem[] {
  const {
    mode,
    list,
    folder,
    currentKey,
    manualOnly,
    browseTargetLabel,
    canPickLocalFolder,
    onClearWorkspace,
    onSelectWorkspaceKey,
    onOpenDirPicker,
    onOpenPathEntry,
    onPickLocalFolder,
  } = input;

  return [
    // A chat may live outside any project; a run always works in one.
    ...(mode === "chat"
      ? [
          {
            kind: "item",
            key: "none",
            label: t("home.noProject"),
            sub: t("home.noProjectHint"),
            icon: <Icon name="chat" size={14} />,
            on: !folder && !currentKey,
            onPick: onClearWorkspace,
          } satisfies MenuItem,
        ]
      : []),
    ...list.map(
      (w): MenuItem => ({
        kind: "item",
        key: w.key,
        label: w.name,
        sub: w.path,
        icon: <span className={`ws-dot av-${hueOf(w.key)}`} />,
        on: !folder && currentKey === w.key,
        onPick: () => onSelectWorkspaceKey(w.key),
      }),
    ),
    ...(manualOnly
      ? [
          {
            kind: "item",
            key: "browse",
            label: `浏览 ${browseTargetLabel} 目录…`,
            sub: `直接查看并选择 ${browseTargetLabel} 上的文件夹`,
            icon: <Icon name="folder" size={14} />,
            onPick: onOpenDirPicker,
          } satisfies MenuItem,
          {
            kind: "item",
            key: "path",
            label: `手动输入 ${browseTargetLabel} 路径…`,
            sub: `这个路径在 ${browseTargetLabel} 上`,
            icon: <Icon name="folder" size={14} />,
            onPick: onOpenPathEntry,
          } satisfies MenuItem,
        ]
      : canPickLocalFolder
        ? [
            {
              kind: "item",
              key: "pick",
              label: t("home.pickFolder"),
              icon: <Icon name="folder" size={14} />,
              onPick: onPickLocalFolder,
            } satisfies MenuItem,
          ]
        : []),
  ];
}

export function buildPresetMenuItems(preset: Preset, onSelect: (p: Preset) => void): MenuItem[] {
  return [
    { kind: "header", key: "preset", label: "托管" },
    ...PRESETS.map((p): MenuItem => ({
      kind: "item",
      key: `preset:${p.key}`,
      label: <span title={p.hint}>{p.label}</span>,
      searchText: p.label,
      on: p.key === preset,
      onPick: () => onSelect(p.key),
    })),
  ];
}
