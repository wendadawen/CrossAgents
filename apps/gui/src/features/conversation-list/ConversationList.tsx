// The list itself: 置顶, one group per project, 其他, and 已归档
// folded at the bottom; with a search, what the hub found inside conversations. It takes the
// view-model and callbacks and fetches nothing. Rows are dragged to reorder them or to move them
// into another project (useRowGestures).
import { useEffect, useRef, useState } from "react";
import { SquarePen } from "lucide-react";
import { storedSet } from "../../lib/pins";
import { markParts } from "../../lib/sidebarTree";
import { ConversationRow } from "./ConversationRow";
import { GroupHeader } from "./GroupHeader";
import { DEFAULT_VISIBLE_ROWS, selectGroupRows, type ConversationGroup, type ConversationListView, type ConversationRow as RowModel } from "./model";
import { createClickSuppressor, useRowGestures, type DropTarget } from "./useRowGestures";
import styles from "./ConversationList.module.css";
import "../../shell/Sidebar.module.css";

/** Groups folded in the list, per browser (by group.key). */
const folded = storedSet("crossagents.listFolded");
/** Groups with > 3 rows expanded via 「更多」, per browser (by group.key). */
const expandedGroups = storedSet("crossagents.listExpanded");

export type ConversationListProps = {
  view: ConversationListView;
  /** The route on screen; its row is marked. */
  currentRoute: string;
  editingKey: string | null;
  /** Hub is still answering the content search. */
  contentPending: boolean;
  loading: boolean;
  onMenu: (row: RowModel, anchor: HTMLElement) => void;
  /** The menu is in the way of a drag. */
  onCloseMenu: () => void;
  onRename: (row: RowModel, title: string) => void;
  onEndRename: () => void;
  /** Row `key` of group `groupKey` was dropped at place `to` of that group. */
  onReorder: (groupKey: string, key: string, to: number) => void;
  /** Group `groupKey` was dragged to place `to` among the reorderable groups. */
  onReorderGroup: (groupKey: string, to: number) => void;
  /** Row `key` was dropped on another project (`group.kind` project or none). */
  onMoveToProject: (key: string, group: ConversationGroup) => void;
  /** Opens a new conversation (shown as a thumb-friendly floating pill on narrow screens). */
  onNew?: () => void;
  /** Opens a new conversation directly scoped to a project folder group. */
  onNewInGroup?: (group: ConversationGroup) => void;
};

function Snippet({ text, terms }: { text: string; terms: string[] }) {
  return (
    <span className={styles.snippet}>
      {markParts(text, terms).map((part, i) => (part.hit ? <mark key={i}>{part.text}</mark> : <span key={i}>{part.text}</span>))}
    </span>
  );
}

export function ConversationList(p: ConversationListProps) {
  const { view } = p;
  const [archivedOpen, setArchivedOpen] = useState(false);
  const closed = folded.use();
  const expanded = expandedGroups.use();
  const [headDrag, setHeadDrag] = useState<{ key: string; to: number } | null>(null);
  const headClickGuardRef = useRef<ReturnType<typeof createClickSuppressor> | null>(null);
  if (!headClickGuardRef.current) headClickGuardRef.current = createClickSuppressor();
  const headDragCleanupRef = useRef<(() => void) | null>(null);
  useEffect(() => {
    return () => {
      headDragCleanupRef.current?.();
      headClickGuardRef.current?.clear();
    };
  }, []);
  const draggableGroups = view.groups.filter((g) => g.kind !== "pinned");
  // Drag a group head (project or 其他): the group under the pointer is where it lands.
  const startHeadDrag = (e: React.PointerEvent, g: ConversationGroup) => {
    if (e.button !== 0 || (e.target as HTMLElement).closest("[data-no-drag]")) return;
    headDragCleanupRef.current?.();
    const x0 = e.clientX, y0 = e.clientY;
    let on = false;
    let to = -1;
    const move = (ev: PointerEvent) => {
      if (!on && Math.hypot(ev.clientX - x0, ev.clientY - y0) < 5) return;
      on = true;
      document.body.style.userSelect = "none";
      const el = document.elementFromPoint(ev.clientX, ev.clientY)?.closest<HTMLElement>("[data-group-key]");
      const at = draggableGroups.findIndex((q) => q.key === el?.dataset.groupKey);
      to = at;
      setHeadDrag({ key: g.key, to: at });
    };
    const cleanup = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", up);
      document.body.style.userSelect = "";
      headDragCleanupRef.current = null;
    };
    const up = () => {
      cleanup();
      setHeadDrag(null);
      if (on) {
        // A click that ends a drag must not toggle the fold, and must self-clear on next tick
        // if no synthetic click fires so later clicks elsewhere are never swallowed.
        headClickGuardRef.current?.arm();
        if (to >= 0) p.onReorderGroup(g.key, to);
      }
    };
    headDragCleanupRef.current = cleanup;
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", up);
  };
  const find = (key: string) => view.groups.flatMap((g) => g.rows).find((r) => r.key === key);

  const { gesture, drag, ghost } = useRowGestures({
    canDrag: (key) => !!find(key) && p.editingKey !== key,
    titleOf: (key) => find(key)?.title ?? "",
    onLongPress: (key, el) => {
      const row = find(key);
      if (row) p.onMenu(row, el);
    },
    onDragStart: p.onCloseMenu,
    onDrop: (key, from, target: DropTarget) => {
      const row = find(key);
      if (!row) return;
      if (target.groupKey === from) {
        if (target.kind !== "row" || target.key === key) return;
        const shown = view.groups.find((g) => g.key === from)?.rows.map((r) => r.key) ?? [];
        const without = shown.filter((k) => k !== key);
        const at = without.indexOf(target.key);
        if (at < 0) return;
        p.onReorder(from, key, target.after ? at + 1 : at);
        return;
      }
      const group = view.groups.find((g) => g.key === target.groupKey);
      if (group && group.kind !== "pinned" && row.movable && group.projectKey !== row.projectKey) p.onMoveToProject(key, group);
    },
  });

  const dragged = drag ? find(drag.key) : undefined;
  // While a row of a project is dragged it can always be dropped out of the project.
  const showNone = !!dragged && dragged.movable && !!dragged.projectKey && !view.groups.some((g) => g.kind === "none");
  const mark = (groupKey: string, key: string): "before" | "after" | null => {
    const o = drag?.over;
    if (!o || o.kind !== "row" || o.groupKey !== groupKey || o.key !== key || o.key === drag?.key) return null;
    return o.after ? "after" : "before";
  };
  const droppable = (g: ConversationGroup) => g.kind !== "pinned" && !!dragged && dragged.movable && g.projectKey !== dragged.projectKey;

  const nudge = (row: RowModel, groupKey: string, dir: -1 | 1) => {
    const shown = view.groups.find((g) => g.key === groupKey)?.rows.map((r) => r.key) ?? [];
    const at = shown.indexOf(row.key);
    const to = at + dir;
    if (at < 0 || to < 0 || to >= shown.length) return;
    p.onReorder(groupKey, row.key, to);
    // The row keeps the focus where it lands.
    requestAnimationFrame(() => document.querySelector<HTMLElement>(`[data-row-key="${CSS.escape(row.key)}"] a`)?.focus());
  };
  const rowOf = (row: RowModel, groupKey: string) => (
    <ConversationRow
      key={row.key}
      row={row}
      selected={row.route === p.currentRoute}
      editing={p.editingKey === row.key}
      dragging={drag?.key === row.key}
      dropMark={drag && drag.groupKey === groupKey ? mark(groupKey, row.key) : null}
      gesture={row.archived ? undefined : gesture(row.key, groupKey)}
      onNudge={row.archived ? undefined : (r, dir) => nudge(r, groupKey, dir)}
      onMenu={p.onMenu}
      onRename={p.onRename}
      onEndRename={p.onEndRename}
    />
  );

  if (p.loading) return <p className={styles.empty}>读取中</p>;
  const { archived } = view;
  return (
    <div className={styles.list}>
      {view.empty ? (
        <p className={styles.empty}>{view.empty === "no-match" ? "没有匹配的对话" : "还没有对话"}</p>
      ) : (
        <>
          {view.groups.map((g) => {
            const over = drag?.over;
            const dropHere = !!over && over.groupKey === g.key && droppable(g);
            const collapsible = g.kind !== "pinned";
            const isFolded = collapsible && closed.has(g.key);
            const isSearching = view.terms.length > 0;
            const { rows: visibleRows, hiddenCount } = collapsible
              ? selectGroupRows(g.rows, { currentRoute: p.currentRoute, expanded: isSearching || expanded.has(g.key) })
              : { rows: g.rows, hiddenCount: 0 };
            const showToggle = collapsible && !isSearching && g.rows.length > DEFAULT_VISIBLE_ROWS;
            return (
              <section key={g.key} className={`${styles.group} ${dropHere || (headDrag && headDrag.key !== g.key && draggableGroups[headDrag.to]?.key === g.key) ? styles.drop : ""}`} data-group-key={g.key} aria-label={g.name}>
                <GroupHeader
                  name={g.name}
                  icon={g.kind === "pinned" ? "pin" : g.kind === "project" ? "folder" : "none"}
                  fold={
                    collapsible
                      ? {
                          open: !closed.has(g.key),
                          onToggle: () => {
                            if (headClickGuardRef.current?.consume()) return;
                            folded.toggle(g.key);
                          },
                          onPointerDown: (e) => startHeadDrag(e, g),
                        }
                      : undefined
                  }
                  action={
                    g.kind === "project" && p.onNewInGroup
                      ? { label: `在 ${g.name} 中新建会话`, onClick: () => p.onNewInGroup!(g) }
                      : undefined
                  }
                />
                {!isFolded && (
                  <div className={styles.rows}>
                    {visibleRows.map((row) => rowOf(row, g.key))}
                    {showToggle && (
                      <button
                        type="button"
                        className={styles.moreBtn}
                        onClick={() => expandedGroups.toggle(g.key)}
                        aria-expanded={hiddenCount === 0}
                      >
                        {hiddenCount > 0 ? `更多 (${hiddenCount})` : "收起"}
                      </button>
                    )}
                  </div>
                )}
              </section>
            );
          })}
          {showNone && (
            <section className={`${styles.group} ${drag?.over?.groupKey === "none" ? styles.drop : ""}`} data-group-key="none">
              <GroupHeader name="其他" />
            </section>
          )}
        </>
      )}

      {view.terms.length > 0 && (view.contentRows.length > 0 || p.contentPending) && (
        <section className={styles.group} aria-busy={p.contentPending}>
          <GroupHeader name="内容里有" />
          {p.contentPending && <span className={styles.hint}>搜索中</span>}
          {view.contentRows.map((hit) => (
            <a key={hit.agentId} className={styles.hit} href={hit.messageId ? `#/s/${encodeURIComponent(hit.agentId)}/m/${encodeURIComponent(hit.messageId)}` : `#/s/${encodeURIComponent(hit.agentId)}`} title={hit.title}>
              <span className={styles.hitTitle}>
                <span>{hit.title}</span>
                {hit.archived && <span className={styles.tag}>已归档</span>}
              </span>
              <Snippet text={hit.snippet} terms={view.terms} />
            </a>
          ))}
        </section>
      )}

      {archived.count > 0 && (
        <section className={styles.group} data-group-key="archived">
          <GroupHeader name="已归档" fold={{ open: archivedOpen, count: archived.count, onToggle: () => setArchivedOpen((v) => !v) }} />
          {archivedOpen && <div className={styles.rows}>{archived.rows.map((row) => rowOf(row, "archived"))}</div>}
        </section>
      )}

      {drag && (
        <div ref={ghost} className={styles.ghost} aria-hidden="true">
          {drag.title}
        </div>
      )}

      {p.onNew && (
        <button type="button" className={styles.fabNew} onClick={p.onNew} aria-label="新对话" title="新对话">
          <SquarePen size={16} strokeWidth={1.75} aria-hidden="true" />
          <span>新对话</span>
        </button>
      )}
    </div>
  );
}
