import type { RemoteNodeInfo } from "@bindings/RemoteNodeInfo";
import { Icon, hueOf } from "../../components";
import { t } from "../../lib/i18n";
import { PRESETS, type Preset } from "../../lib/policy";
import type { MenuItem } from "../../menu";
import { OsIcon } from "../../osIcon";
import type { MachineOs } from "./HomeComposer";
import type { Mode, WorkspaceOption } from "./model";

export function normalizeMachineOs(os?: string | null): MachineOs {
  const v = os?.trim().toLowerCase();
  if (v === "windows") return "windows";
  if (v === "macos" || v === "darwin") return "macos";
  if (v === "linux") return "linux";
  return undefined;
}

export function buildWorkspaceMenuItems(input: {
  mode: Mode;
  list: readonly WorkspaceOption[];
  folder?: string;
  currentKey?: string;
  manualOnly: boolean;
  isRemoteNode: boolean;
  activeRemote?: RemoteNodeInfo;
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
    isRemoteNode,
    activeRemote,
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
            label: isRemoteNode && activeRemote ? `手动输入 ${activeRemote.name} 路径…` : `手动输入 ${browseTargetLabel} 路径…`,
            sub:
              isRemoteNode && activeRemote
                ? `这个路径在 ${activeRemote.name}（${activeRemote.os}）上`
                : `这个路径在 ${browseTargetLabel} 上`,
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

export function buildNodeMenuItems(input: {
  remoteNodes: readonly RemoteNodeInfo[];
  localNode?: RemoteNodeInfo;
  centreLabel: string;
  isRemoteNode: boolean;
  activeNodeId: string;
  onSelectNode: (nodeId: string) => void;
}): MenuItem[] {
  const { remoteNodes, localNode, centreLabel, isRemoteNode, activeNodeId, onSelectNode } = input;
  if (remoteNodes.length === 0) return [];
  const localPlugins = localNode?.plugins?.filter((p) => p.installed).map((p) => p.name) ?? [];
  return [
    {
      kind: "item",
      key: "node:local",
      label: centreLabel,
      sub: `中心 · 在线${localPlugins.length ? ` · ${localPlugins.join(" / ")}` : ""}`,
      icon: <OsIcon os={normalizeMachineOs(localNode?.os)} size={14} />,
      on: !isRemoteNode,
      onPick: () => onSelectNode(""),
    },
    ...remoteNodes.map((n): MenuItem => {
      const installed = (n.plugins ?? []).filter((p) => p.installed).map((p) => p.name);
      return {
        kind: "item",
        key: `node:${n.id}`,
        label: n.name,
        sub: n.online ? `在线${installed.length ? ` · ${installed.join(" / ")}` : ` · ${n.os}`}` : "离线",
        icon: <OsIcon os={normalizeMachineOs(n.os)} size={14} />,
        on: activeNodeId === n.id,
        disabled: !n.online,
        onPick: () => onSelectNode(n.id),
      };
    }),
  ];
}
