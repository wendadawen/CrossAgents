// A conversation-list row's menu (docs/design/v4 §5.3, §6.2): 重命名, 移到项目…, 置顶, 归档.
// On the desktop it opens at the pointer (right click) or under the row's ⋯ button; on a touch
// screen a long press opens it as a bottom sheet. 「移到项目…」 swaps the list for the projects
// it can go to, both ways. A work group's row has 重命名 and 置顶 only (the hub archives
// conversations, not work groups). The touch sheet also has 上移 / 下移 for the row
// and 分组上移 / 分组下移 for its project group: a phone has no dragging (§6.2).

import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type KeyboardEvent, type ReactNode, type RefObject } from "react";
import { createPortal } from "react-dom";
import { ChevronLeft, ChevronRight } from "lucide-react";
import type { Agent } from "@bindings/Agent";
import { api } from "../api";
import { placeMenu, type MenuPlace } from "../menu";
import { CENTRE_MACHINE } from "../lib/sidebarTree";
import { t } from "../lib/i18n";
import { usabilityOf } from "../lib/sessionChoice";
import { useBackHandler } from "../lib/useBackHandler";
import { agentMachineKey } from "../nodes";
import { useWorkspaces, wsKey } from "../workspace";
import { AdaptiveSheet } from "./AdaptiveSheet";

export type MenuAnchor = { top: number; bottom: number; left: number; right: number };

/** The row a menu is about, as much as the menu needs. */
export type MenuRow = {
  kind: "work" | "agent";
  title: string;
  /** The project's normalized path; "" outside any project. */
  projectKey: string;
  /** The project's path as recorded, for asking the hub about the session. */
  projectPath: string;
  agent?: Agent;
  archived: boolean;
  pinned: boolean;
};

export type MenuActions = {
  rename: () => void;
  togglePin: () => void;
  /** `path` null: out of any project. */
  move: (path: string | null, name: string) => void;
  archive: (archived: boolean) => void;
  /** Moves by hand, each only when there is room that way (see listOrder.ts). */
  order?: { up?: () => void; down?: () => void; groupUp?: () => void; groupDown?: () => void };
};

/** `next`: opens another list in place; `stay`: the menu stays open after it (moving one place at a time). */
type Entry = { key: string; label: ReactNode; sub?: string; reason?: string; on?: () => void; next?: boolean; stay?: boolean };

/** Why the session cannot move now (busy on a task, or a driver that cannot change directory); undefined while unknown or when it can. */
function useMoveBlock(row: MenuRow): string | undefined {
  const [reason, setReason] = useState<string | undefined>();
  const agent = row.kind === "agent" && !row.archived ? row.agent : undefined;
  useEffect(() => {
    if (!agent) return;
    let live = true;
    api.sessionCandidates(row.projectKey ? row.projectPath : undefined).then(
      (res) => {
        const found = res.sessions?.find((c) => c.agent.id === agent.id);
        const use = found ? usabilityOf(found) : undefined;
        if (live) setReason(use && !use.selectable && use.reason ? t(use.reason.key, use.reason.vars) : undefined);
      },
      // Unknown: the hub still refuses a move it cannot make, and the list says why.
      () => {},
    );
    return () => {
      live = false;
    };
  }, [agent, row.projectKey, row.projectPath]);
  return reason;
}

function MoveTargets({ row, actions, close }: { row: MenuRow; actions: MenuActions; close: () => void }) {
  const { list } = useWorkspaces();
  const agent = row.agent!;
  const machine = agentMachineKey(agent);
  // A project is offered on the machine its sessions run on; one with none yet is the hub's own.
  const onMachine = (agents: Agent[]) => (agents.length ? agents.some((a) => agentMachineKey(a) === machine) : machine === CENTRE_MACHINE);
  const pickFolder = machine === CENTRE_MACHINE ? window.crossagents?.pickFolder : undefined;
  const entries: Entry[] = [];
  if (row.projectKey) {
    entries.push(
      machine === CENTRE_MACHINE
        ? { key: "out", label: "不在项目里", on: () => actions.move(null, "") }
        : { key: "out", label: "不在项目里", reason: "远程电脑上的对话不能移出项目" },
    );
  }
  for (const ws of list) {
    if (ws.key === row.projectKey || !onMachine(ws.agents)) continue;
    entries.push({ key: ws.key, label: ws.name, sub: ws.path, on: () => actions.move(ws.path, ws.name) });
  }
  if (pickFolder) {
    entries.push({
      key: "pick",
      label: t("home.pickFolder"),
      on: async () => {
        const dir = await pickFolder();
        if (!dir || wsKey(dir) === row.projectKey) return;
        actions.move(dir, list.find((w) => w.key === wsKey(dir))?.name ?? dir.replace(/[\\/]+$/, "").split(/[\\/]/).pop() ?? dir);
      },
    });
  }
  if (!entries.length) entries.push({ key: "none", label: "没有别的项目", reason: "先在新对话里选一个项目" });
  return <Entries entries={entries} close={close} />;
}

function Entries({ entries, close }: { entries: Entry[]; close: () => void }) {
  return (
    <>
      {entries.map((e) => (
        <button
          key={e.key}
          type="button"
          role="menuitem"
          className={`ca-row-menu-item ${e.reason ? "off" : ""}`}
          aria-disabled={e.reason ? true : undefined}
          title={e.reason ?? e.sub}
          onClick={() => {
            if (e.reason || !e.on) return;
            if (!e.next && !e.stay) close();
            void e.on();
          }}
        >
          <span className="ca-row-menu-label">{e.label}</span>
          {e.next && <ChevronRight size={14} aria-hidden="true" />}
        </button>
      ))}
    </>
  );
}

function MenuBody({ row, actions, close, sheet = false }: { row: MenuRow; actions: MenuActions; close: () => void; sheet?: boolean }) {
  const [moving, setMoving] = useState(false);
  const block = useMoveBlock(row);
  if (moving) {
    return (
      <>
        <button type="button" role="menuitem" className="ca-row-menu-item ca-row-menu-back" onClick={() => setMoving(false)}>
          <ChevronLeft size={14} aria-hidden="true" />
          <span className="ca-row-menu-label">移到项目</span>
        </button>
        <MoveTargets row={row} actions={actions} close={close} />
      </>
    );
  }
  const entries: Entry[] = [{ key: "rename", label: "重命名", on: actions.rename }];
  if (row.kind === "agent" && !row.archived) {
    entries.push({ key: "move", label: "移到项目…", reason: block, next: true, on: () => setMoving(true) });
  }
  if (!row.archived) entries.push({ key: "pin", label: row.pinned ? "取消置顶" : "置顶", on: actions.togglePin });
  const order = sheet && !row.archived ? actions.order : undefined;
  if (order?.up) entries.push({ key: "up", label: "上移", on: order.up, stay: true });
  if (order?.down) entries.push({ key: "down", label: "下移", on: order.down, stay: true });
  if (order?.groupUp) entries.push({ key: "group-up", label: "分组上移", on: order.groupUp, stay: true });
  if (order?.groupDown) entries.push({ key: "group-down", label: "分组下移", on: order.groupDown, stay: true });
  if (row.kind === "agent") {
    entries.push(row.archived ? { key: "restore", label: "恢复", on: () => actions.archive(false) } : { key: "archive", label: "归档", on: () => actions.archive(true) });
  }
  return <Entries entries={entries} close={close} />;
}

/** Arrow keys move between the items, Escape closes; focus starts on the first item. */
function useMenuKeys(el: RefObject<HTMLDivElement | null>, close: () => void, ready: boolean) {
  useEffect(() => {
    if (ready) el.current?.querySelector<HTMLElement>("[role=menuitem]")?.focus();
  }, [el, ready]);
  return (e: KeyboardEvent) => {
    const items = [...(el.current?.querySelectorAll<HTMLElement>("[role=menuitem]") ?? [])];
    const at = items.indexOf(document.activeElement as HTMLElement);
    if (e.key === "Escape") close();
    else if (e.key === "ArrowDown") items[(at + 1) % items.length]?.focus();
    else if (e.key === "ArrowUp") items[(at - 1 + items.length) % items.length]?.focus();
    else return;
    e.preventDefault();
  };
}

function Popover({ anchor, row, actions, close }: { anchor: MenuAnchor; row: MenuRow; actions: MenuActions; close: () => void }) {
  const el = useRef<HTMLDivElement>(null);
  const [place, setPlace] = useState<MenuPlace | null>(null);
  const [view, setView] = useState(0);
  useLayoutEffect(() => {
    const menu = el.current;
    if (!menu) return;
    setPlace(placeMenu(anchor, { width: menu.offsetWidth, height: menu.scrollHeight }, { width: window.innerWidth, height: window.innerHeight }, { align: "left" }));
  }, [anchor, view]);
  useBackHandler(true, close);
  useEffect(() => {
    const away = (e: MouseEvent) => {
      if (!el.current?.contains(e.target as Node)) close();
    };
    const scrolled = (e: Event) => {
      if (!(e.target instanceof Node && el.current?.contains(e.target))) close();
    };
    window.addEventListener("mousedown", away);
    window.addEventListener("scroll", scrolled, true);
    window.addEventListener("resize", close);
    return () => {
      window.removeEventListener("mousedown", away);
      window.removeEventListener("scroll", scrolled, true);
      window.removeEventListener("resize", close);
    };
  }, [close]);
  const onKey = useMenuKeys(el, close, place !== null);
  const style: CSSProperties = place
    ? { top: place.top ?? "auto", bottom: place.bottom ?? "auto", left: place.left, maxHeight: place.maxHeight }
    : { top: 0, left: 0, visibility: "hidden" };
  return createPortal(
    <div
      ref={el}
      className="ca-row-menu"
      role="menu"
      aria-label={row.title}
      style={style}
      onKeyDown={onKey}
      // Swapping to the project list changes the height: place it again.
      onClickCapture={() => requestAnimationFrame(() => setView((n) => n + 1))}
    >
      <MenuBody row={row} actions={actions} close={close} />
    </div>,
    document.body,
  );
}

/** The menu for `row`: a popover at `anchor`, or a bottom sheet when `anchor` is null (touch). */
export function ConvRowMenu({ anchor, row, actions, close }: { anchor: MenuAnchor | null; row: MenuRow; actions: MenuActions; close: () => void }) {
  if (anchor) return <Popover anchor={anchor} row={row} actions={actions} close={close} />;
  return (
    <AdaptiveSheet open title={row.title} onClose={close} className="ca-row-sheet">
      <div className="ca-row-sheet-list" role="menu" aria-label={row.title}>
        <MenuBody row={row} actions={actions} close={close} sheet />
      </div>
    </AdaptiveSheet>
  );
}
