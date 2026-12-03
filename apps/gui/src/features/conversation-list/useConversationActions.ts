import { createElement, useCallback, useEffect, useRef, useState } from "react";
import { api, errorText } from "../../api";
import { storedSet, togglePinned } from "../../lib/pins";
import { ownChatDir } from "../../lib/sidebarTree";
import { useHubInfo } from "../../state/hub";
import { navigate } from "../../state/router";
import { selectWorkspace, useWorkspaces } from "../../state/workspace";
import { Icon } from "../../ui";
import { Pencil } from "lucide-react";
import type { MenuItem } from "../../ui/Menu";
import { moveTo, type ConversationGroup, type ConversationRow as RowModel } from "./model";

/** The order the person gave rows by dragging, per browser. */
const rowOrder = storedSet("crossagents.listOrder.rows");
/** The order the person gave projects by dragging their heads. */
const groupOrder = storedSet("crossagents.listOrder.groups");

type Toast = { text: string; undo?: () => void };
type MenuState = { row: RowModel; step: "main" | "move" };

export function useConversationActions(opts: {
  reloadAgents: () => void;
  reloadWorks: () => void;
}) {
  const { reloadAgents, reloadWorks } = opts;
  const hubInfo = useHubInfo();
  const workspaces = useWorkspaces();
  const order = rowOrder.use();
  const gOrder = groupOrder.use();

  const [editingKey, setEditingKey] = useState<string | null>(null);
  const [menu, setMenu] = useState<MenuState | null>(null);
  const anchorRef = useRef<HTMLElement | null>(null);
  const [toast, setToast] = useState<Toast | null>(null);
  const toastTimer = useRef<number | undefined>(undefined);

  const say = useCallback((next: Toast) => {
    window.clearTimeout(toastTimer.current);
    setToast(next);
    toastTimer.current = window.setTimeout(() => setToast(null), next.undo ? 6000 : 3200);
  }, []);
  useEffect(() => () => window.clearTimeout(toastTimer.current), []);

  const workId = (row: RowModel) => row.key.replace(/^team:/, "");
  const rename = (row: RowModel, title: string) => {
    setEditingKey(null);
    const done = row.kind === "team" ? api.renameWork(row.workId ?? workId(row), title) : api.setTopic(row.agentId!, title);
    done.then(
      () => (row.kind === "team" ? reloadWorks() : reloadAgents()),
      (err) => say({ text: `没能重命名：${errorText(err)}` }),
    );
  };

  const moveRow = (row: RowModel, path: string | null, name: string) => {
    const hubHome = hubInfo.data?.home;
    if (!row.agentId) return;
    if (path === null && !hubHome) {
      say({ text: "没能移出项目：还不知道 hub 的目录" });
      return;
    }
    api.setAgentCwd(row.agentId, path ?? ownChatDir(hubHome!, row.agentId)).then(
      () => {
        reloadAgents();
        say({ text: path === null ? `「${row.title}」已移出项目` : `「${row.title}」已移到 ${name}` });
      },
      (err) => say({ text: `没能移动「${row.title}」：${errorText(err)}` }),
    );
  };

  const archive = (row: RowModel, archived: boolean) => {
    if (row.kind === "agent" && !row.agentId) return;
    if (row.kind === "team" && !row.workId) return;
    const set = (on: boolean) =>
      row.kind === "team"
        ? api.archiveWork(row.workId!, on).then(() => {
            reloadWorks();
            reloadAgents();
          })
        : api.archiveAgent(row.agentId!, on).then(() => reloadAgents());
    set(archived).then(
      () =>
        say(
          archived
            ? {
                text: `「${row.title}」已归档`,
                undo: () => {
                  setToast(null);
                  set(false).catch((err) => say({ text: `没能恢复：${errorText(err)}` }));
                },
              }
            : { text: `「${row.title}」已恢复` },
        ),
      (err) => say({ text: `没能${archived ? "归档" : "恢复"}：${errorText(err)}` }),
    );
  };

  const reorder = (groups: ConversationGroup[], groupKey: string, key: string, to: number) => {
    const shown = groups.find((g) => g.key === groupKey)?.rows.map((r) => r.key) ?? [];
    const next = moveTo(shown, [...order], key, to);
    if (next) rowOrder.replace(next);
  };

  const reorderGroup = (groups: ConversationGroup[], key: string, to: number) => {
    const shown = groups.filter((g) => g.kind !== "pinned").map((g) => g.key);
    const next = moveTo(shown, [...gOrder], key, to);
    if (next) groupOrder.replace(next);
  };

  const dropOnProject = (groups: ConversationGroup[], key: string, group: ConversationGroup) => {
    const row = groups.flatMap((g) => g.rows).find((r) => r.key === key);
    if (row) moveRow(row, group.projectKey ? group.projectPath : null, group.name);
  };

  const openMenu = useCallback((row: RowModel, anchor: HTMLElement) => {
    anchorRef.current = anchor;
    setMenu({ row, step: "main" });
  }, []);
  const closeMenu = useCallback(() => setMenu(null), []);

  const menuItems = (state: MenuState): MenuItem[] => {
    const { row } = state;
    if (state.step === "move") {
      const items: MenuItem[] = [];
      if (row.projectKey) items.push({ label: "移出项目", icon: createElement(Icon, { name: "folder" }), onSelect: () => moveRow(row, null, "") });
      for (const ws of workspaces.list) {
        if (ws.key === row.projectKey) continue;
        items.push({ label: ws.name, metadata: { text: ws.path }, icon: createElement(Icon, { name: "folder" }), onSelect: () => moveRow(row, ws.path, ws.name) });
      }
      return items.length ? items : [{ label: "没有别的项目", disabled: true, onSelect: () => {} }];
    }
    const items: MenuItem[] = [{ label: "重命名", icon: createElement(Pencil, { size: 14, strokeWidth: 1.75, "aria-hidden": true }), onSelect: () => setEditingKey(row.key) }];
    if (row.movable) {
      items.push({
        label: "移到项目…",
        icon: createElement(Icon, { name: "folder" }),
        onSelect: () => {
          // The menu closes on a choice; the project list opens in its place.
          requestAnimationFrame(() => setMenu({ row, step: "move" }));
        },
      });
    }
    if (!row.archived) items.push({ label: row.pinned ? "取消置顶" : "置顶", icon: createElement(Icon, { name: "pin" }), onSelect: () => togglePinned(row.pinKey) });
    if (row.kind === "agent" || row.kind === "team") {
      items.push(row.archived ? { label: "恢复", icon: createElement(Icon, { name: "restore" }), onSelect: () => archive(row, false) } : { label: "归档", icon: createElement(Icon, { name: "archive" }), onSelect: () => archive(row, true) });
    }
    return items;
  };

  const openNew = () => {
    selectWorkspace("");
    navigate("new");
  };
  const openNewInProject = (group: ConversationGroup) => {
    selectWorkspace(group.projectPath || group.projectKey);
    navigate("new");
  };

  return {
    order,
    gOrder,
    editingKey,
    setEditingKey,
    menu,
    anchorRef,
    toast,
    rename,
    reorder,
    reorderGroup,
    dropOnProject,
    openMenu,
    closeMenu,
    menuItems,
    openNew,
    openNewInProject,
  };
}
