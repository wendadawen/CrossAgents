import { t } from "../../lib/i18n";
import { PRESETS, type Preset } from "../../lib/policy";
import { wsKey } from "../../lib/projectView";
import { hueOf } from "../../lib/text";
import { Icon } from "../../ui";
import type { MenuItem } from "../../ui/Menu";
import type { Mode, WorkspaceOption } from "./model";
import styles from "./Home.module.css";

export const wsDotClass = (path: string) => `${styles.wsDot} av-${hueOf(wsKey(path))}`;

export function buildWorkspaceMenuItems(input: {
  mode: Mode;
  list: readonly WorkspaceOption[];
  folder?: string;
  currentKey?: string;
  browseTargetLabel: string;
  onClearWorkspace: () => void;
  onSelectWorkspaceKey: (key: string) => void;
  onOpenDirPicker: () => void;
  onOpenPathEntry: () => void;
}): MenuItem[] {
  const {
    mode,
    list,
    folder,
    currentKey,
    browseTargetLabel,
    onClearWorkspace,
    onSelectWorkspaceKey,
    onOpenDirPicker,
    onOpenPathEntry,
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
        icon: <span className={`${styles.wsDot} av-${hueOf(w.key)}`} />,
        on: !folder && currentKey === w.key,
        onPick: () => onSelectWorkspaceKey(w.key),
      }),
    ),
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
