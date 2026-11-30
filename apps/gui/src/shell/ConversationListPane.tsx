import { useCallback, useEffect, useMemo, useRef, useState, type DragEvent, type ReactNode } from "react";
import { ChevronDown, ChevronRight, MoreHorizontal, Plus, Search, X } from "lucide-react";
import type { Agent } from "@bindings/Agent";
import type { SessionSearchHit } from "@bindings/SessionSearchHit";
import type { Work } from "@bindings/Work";
import { useDelivery, useUnread } from "../activity";
import { api, errorText } from "../api";
import { Avatar, displayName, sessionLabel, useAgents, vendorName } from "../components";
import { useConnectionStatus, useHubInfo, useWorks } from "../hub";
import { onConvSearch } from "../lib/convSearch";
import { useFeatureSupport } from "../lib/features";
import { listTime } from "../lib/listTime";
import { prettyModel } from "../lib/models";
import { pinKey, storedSet, togglePinned, usePinned } from "../lib/pins";
import { CENTRE_MACHINE, contentRows, dropMoves, groupRows, markParts, ownChatDir, rowMatches, searchTerms, type ContentRow, type ListRow } from "../lib/sidebarTree";
import { isTouchPrimary } from "../lib/useInputMode";
import { WorkTitleEditor } from "../lib/WorkTitleEditor";
import { agentMachineKey, isRemoteNodeId, useNodes } from "../nodes";
import { useQuestions } from "../questions";
import { navigate, useRoute } from "../router";
import { homeOf, isConversation, projectOf, selectWorkspace, wsKey, wsName } from "../workspace";
import { ConvRowMenu, type MenuActions, type MenuAnchor } from "./ConvRowMenu";
import { applyOrder, moveKey } from "./listOrder";

/** One row of the list: a conversation, or a work group (shown by its lead). */
type ConvEntry = ListRow & {
  /** The project's path as recorded; "" outside any project. */
  projectPath: string;
  updatedAt: string;
  /** Whose face the row shows and whose state it reports. */
  agent?: Agent;
  archived: boolean;
};

/** How long a finger rests on a row before its menu opens (docs/design/v4 §6.2). */
const LONG_PRESS_MS = 500;
/** How long the list waits after the last key before asking the hub to search the content. */
const CONTENT_SEARCH_DELAY_MS = 300;
/** A row being dragged carries its id under this type. */
const DRAG_TYPE = "application/x-crossagents-conversation";

/** The 15px pin used on rows and in the 置顶 head; `filled` once pinned. */
export function PinIcon({ filled = false, size = 15 }: { filled?: boolean; size?: number }) {
  return (
    <svg className="ca-pin-icon" width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={1.8} strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d="M9 4h6l-1 5 3 3v2H7v-2l3-3z" fill={filled ? "currentColor" : "none"} />
      <path d="M12 14v6" />
    </svg>
  );
}

const rowKey = (entry: Pick<ConvEntry, "kind" | "id">) => `${entry.kind}:${entry.id}`;

/** The order the person gave rows and project groups by hand (the touch menu's 上移 / 下移), per browser. */
const rowOrder = storedSet("crossagents.listOrder.rows");
const groupOrder = storedSet("crossagents.listOrder.groups");

function ConvRow({
  entry,
  selected,
  waiting,
  pinned,
  editing,
  onMenu,
  onRename,
  onEndRename,
  onDragStart,
  onDragEnd,
}: {
  entry: ConvEntry;
  selected: boolean;
  waiting: boolean;
  pinned: boolean;
  editing: boolean;
  /** `anchor` null: open as a bottom sheet (touch). */
  onMenu: (entry: ConvEntry, anchor: MenuAnchor | null) => void;
  onRename: (entry: ConvEntry, title: string) => void;
  onEndRename: () => void;
  onDragStart: (entry: ConvEntry) => void;
  onDragEnd: () => void;
}) {
  const agent = entry.agent;
  const delivery = useDelivery(agent?.id ?? "");
  const unread = useUnread()[agent?.id ?? ""];
  const busy = agent ? (delivery ? delivery.state !== "idle" : agent.status === "running") : false;
  const failed = agent?.status === "error" || unread?.kind === "error";
  // One mark at most, and none when nothing is going on. Waiting is for the person, so it shows
  // on every row but the one they are already looking at.
  const mark: { tone: string; word: string } | null =
    waiting && !selected ? { tone: "you", word: "待你确认" } : failed ? { tone: "back", word: "出错" } : busy ? { tone: "act", word: "在做" } : null;
  const time = listTime(entry.updatedAt);
  const pinWord = pinned ? "取消置顶" : "置顶";

  // A long press opens the menu; the click that ends it opens nothing.
  const press = useRef<{ timer: number; x: number; y: number } | null>(null);
  const pressed = useRef(false);
  const cancelPress = () => {
    if (press.current) window.clearTimeout(press.current.timer);
    press.current = null;
  };
  useEffect(() => cancelPress, []);
  const canDrag = entry.kind === "agent" && !entry.archived && !editing;

  return (
    <div
      className={`ca-conv-row ${selected ? "selected" : ""}`}
      draggable={canDrag && !isTouchPrimary()}
      onDragStart={(e) => {
        if (!canDrag) return;
        e.dataTransfer.setData(DRAG_TYPE, entry.id);
        e.dataTransfer.effectAllowed = "move";
        onDragStart(entry);
      }}
      onDragEnd={onDragEnd}
      onContextMenu={(e) => {
        if (editing) return;
        e.preventDefault();
        // A long press on Android fires contextmenu too: the same sheet either way.
        onMenu(entry, isTouchPrimary() ? null : { top: e.clientY, bottom: e.clientY, left: e.clientX, right: e.clientX });
      }}
      onPointerDown={(e) => {
        if (e.pointerType !== "touch" || editing) return;
        pressed.current = false;
        cancelPress();
        press.current = {
          x: e.clientX,
          y: e.clientY,
          timer: window.setTimeout(() => {
            press.current = null;
            pressed.current = true;
            navigator.vibrate?.(10);
            onMenu(entry, null);
          }, LONG_PRESS_MS),
        };
      }}
      onPointerMove={(e) => {
        if (press.current && Math.hypot(e.clientX - press.current.x, e.clientY - press.current.y) > 10) cancelPress();
      }}
      onPointerUp={cancelPress}
      onPointerCancel={cancelPress}
      onClickCapture={(e) => {
        if (!pressed.current) return;
        pressed.current = false;
        e.preventDefault();
        e.stopPropagation();
      }}
    >
      {editing ? (
        <div className="ca-conv-open">
          <span className={`ca-conv-av ${entry.kind === "work" ? "grp" : ""}`}>
            {agent ? <Avatar agent={agent} size={22} /> : <span className="avatar ca-conv-av-blank" aria-hidden="true" />}
          </span>
          <WorkTitleEditor
            className="ca-conv-rename"
            label={entry.kind === "work" ? "工作组名称" : "对话名称"}
            value={entry.title}
            onSave={(title) => onRename(entry, title)}
            onCancel={onEndRename}
          />
        </div>
      ) : (
        <button
          type="button"
          className="ca-conv-open"
          onClick={() => navigate(entry.kind === "work" ? "work" : "s", entry.id)}
          aria-current={selected ? "page" : undefined}
          title={entry.title}
        >
          <span className={`ca-conv-av ${entry.kind === "work" ? "grp" : ""}`}>
            {agent ? <Avatar agent={agent} size={22} /> : <span className="avatar ca-conv-av-blank" aria-hidden="true" />}
          </span>
          <span className="ca-conv-name">{entry.title}</span>
          {mark && <span className={`v3-dot ${mark.tone}`} title={mark.word} aria-label={mark.word} role="img" />}
          {pinned ? (
            <span className="ca-conv-pinned" title="已置顶">
              <PinIcon filled />
            </span>
          ) : (
            time && <span className="ca-conv-time">{time}</span>
          )}
        </button>
      )}
      {!editing && (
        <span className="ca-conv-acts">
          {!entry.archived && (
            <button type="button" className="v3-ib sm" onClick={() => togglePinned(entry.pin)} title={pinWord} aria-label={`${pinWord}：${entry.title}`}>
              <PinIcon filled={pinned} />
            </button>
          )}
          <button
            type="button"
            className="v3-ib sm"
            onClick={(e) => {
              const r = e.currentTarget.getBoundingClientRect();
              onMenu(entry, { top: r.top, bottom: r.bottom, left: r.left, right: r.right });
            }}
            title="更多"
            aria-label={`更多：${entry.title}`}
            aria-haspopup="menu"
          >
            <MoreHorizontal size={15} />
          </button>
        </span>
      )}
    </div>
  );
}

/** A group of rows; with `drop`, a conversation dragged onto it moves into its project. */
function Group({ head, children, drop }: { head: ReactNode; children: ReactNode; drop?: { active: boolean; over: (e: DragEvent) => void; leave: (e: DragEvent) => void; drop: (e: DragEvent) => void } }) {
  return (
    <section
      className={`ca-conv-group ${drop?.active ? "drop" : ""}`}
      onDragOver={drop?.over}
      onDragEnter={drop?.over}
      onDragLeave={drop?.leave}
      onDrop={drop?.drop}
    >
      <h3 className="v3-gh">{head}</h3>
      {children}
    </section>
  );
}

function Snippet({ text, terms }: { text: string; terms: string[] }) {
  return (
    <span className="ca-hit-snippet">
      {markParts(text, terms).map((part, i) => (part.hit ? <mark key={i}>{part.text}</mark> : <span key={i}>{part.text}</span>))}
    </span>
  );
}

function ContentHit({ row, terms, agent }: { row: ContentRow; terms: string[]; agent?: Agent }) {
  return (
    <button
      type="button"
      className="ca-hit"
      onClick={() => (row.messageId ? navigate("s", row.agentId, "m", row.messageId) : navigate("s", row.agentId))}
      title={row.title}
    >
      <span className="ca-conv-av">{agent ? <Avatar agent={agent} size={22} /> : <span className="avatar ca-conv-av-blank" aria-hidden="true" />}</span>
      <span className="ca-hit-text">
        <span className="ca-hit-title">
          <span className="ca-conv-name">{row.title}</span>
          {row.archived && <span className="ca-hit-tag">已归档</span>}
        </span>
        <Snippet text={row.snippet} terms={terms} />
      </span>
    </button>
  );
}

type Toast = { text: string; undo?: () => void };

export function ConversationListPane() {
  const route = useRoute();
  const [section, activeId] = route;
  const workSupport = useFeatureSupport("work");
  const agents = useAgents();
  const works = useWorks(!workSupport.known || (workSupport.show && !workSupport.disabled));
  const nodes = useNodes();
  const hubInfo = useHubInfo();
  const questions = useQuestions();
  const connStatus = useConnectionStatus();
  const pinned = usePinned();
  const rowOrderSet = rowOrder.use();
  const groupOrderSet = groupOrder.use();

  const [query, setQuery] = useState("");
  const [searchOpen, setSearchOpen] = useState(false);
  const [machineFilter, setMachineFilter] = useState<string>("all");
  const [showArchived, setShowArchived] = useState(false);
  const searchInput = useRef<HTMLInputElement>(null);

  const hubLabel = hubInfo.data?.machine?.hostname || "中心电脑";
  const remoteNodes = (nodes.data ?? []).filter((n) => !n.local);

  // ⌘K / Ctrl+K and the menu bar: open the field (it hides behind an icon on a narrow window) and focus it.
  const [focusAsk, setFocusAsk] = useState(0);
  useEffect(
    () =>
      onConvSearch(() => {
        setSearchOpen(true);
        setFocusAsk((n) => n + 1);
      }),
    [],
  );
  useEffect(() => {
    if (!focusAsk) return;
    const frame = requestAnimationFrame(() => {
      searchInput.current?.focus();
      searchInput.current?.select();
    });
    return () => cancelAnimationFrame(frame);
  }, [focusAsk]);

  const waitingAgents = useMemo(() => {
    const set = new Set<string>();
    for (const q of questions.data?.items ?? []) {
      if (q.status === "open") set.add(q.from);
    }
    return set;
  }, [questions.data]);

  const { activeEntries, archivedEntries } = useMemo(() => {
    const allAgents = agents.data ?? [];
    const byId = new Map(allAgents.map((a) => [a.id, a]));
    const workLeadIds = new Set<string>((works.data ?? []).map((w: Work) => w.lead));
    const machineName = (key: string) =>
      key === CENTRE_MACHINE ? hubLabel : (remoteNodes.find((n) => n.id === key || n.name === key)?.name ?? (isRemoteNodeId(key) ? key : hubLabel));

    const active: ConvEntry[] = [];
    const archived: ConvEntry[] = [];

    for (const w of works.data ?? []) {
      const lead = byId.get(w.lead);
      const mKey = lead ? agentMachineKey(lead) : CENTRE_MACHINE;
      active.push({
        kind: "work",
        id: w.id,
        title: w.title || wsName(w.repo) || "工作组",
        project: wsName(w.repo) || "",
        projectKey: w.repo ? wsKey(w.repo) : "",
        projectPath: w.repo || "",
        searchText: ["工作组", machineName(mKey), lead ? vendorName(lead.plugin) : ""].join(" "),
        machineKey: mKey,
        updatedAt: w.updated_at || w.created_at,
        agent: lead,
        pin: pinKey.work(w.id),
        archived: false,
      });
    }

    for (const a of allAgents) {
      if (workLeadIds.has(a.id)) continue;
      if (!isConversation(a, byId) && !waitingAgents.has(a.id)) continue;
      const mKey = agentMachineKey(a);
      const project = projectOf(a) ?? "";
      const entry: ConvEntry = {
        kind: "agent",
        id: a.id,
        // The conversation's title; the face already says who it is with (docs/design/v4 §6.2).
        title: a.topic?.trim() || sessionLabel(a),
        project,
        projectKey: project ? wsKey(homeOf(a)) : "",
        projectPath: project ? homeOf(a) : "",
        searchText: [displayName(a), a.model ? prettyModel(a.model) : "", vendorName(a.plugin), machineName(mKey)].join(" "),
        machineKey: mKey,
        updatedAt: a.created_at,
        agent: a,
        pin: pinKey.session(a.id),
        archived: !!a.archived_at,
      };
      if (a.archived_at) archived.push(entry);
      else active.push(entry);
    }

    const newest = (a: ConvEntry, b: ConvEntry) => Date.parse(b.updatedAt) - Date.parse(a.updatedAt);
    active.sort(newest);
    archived.sort(newest);
    return { activeEntries: active, archivedEntries: archived };
  }, [agents.data, works.data, remoteNodes, hubLabel, waitingAgents]);

  const q = query.trim();
  const terms = searchTerms(q);
  const visibleActive = applyOrder(
    activeEntries.filter((e) => rowMatches(e, q, machineFilter)),
    rowKey,
    [...rowOrderSet],
  );
  const visibleArchived = archivedEntries.filter((e) => rowMatches(e, q, machineFilter));
  const grouped = groupRows(visibleActive, pinned);
  const groups = { ...grouped, projects: applyOrder(grouped.projects, (g) => g.key, [...groupOrderSet]) };

  // 「内容里有」: what the hub finds in the conversations' words, archived ones included.
  const [content, setContent] = useState<{ query: string; hits: SessionSearchHit[] } | null>(null);
  useEffect(() => {
    if ([...q].length < 2) {
      setContent(null);
      return;
    }
    let live = true;
    const timer = window.setTimeout(() => {
      api.searchSessions(q, { archived: true, limit: 20 }).then(
        (res) => live && setContent({ query: q, hits: res.hits }),
        () => live && setContent({ query: q, hits: [] }),
      );
    }, CONTENT_SEARCH_DELAY_MS);
    return () => {
      live = false;
      window.clearTimeout(timer);
    };
  }, [q]);
  const agentById = useMemo(() => new Map((agents.data ?? []).map((a) => [a.id, a])), [agents.data]);
  const hitRows = useMemo(() => {
    if (!content || content.query !== q) return [];
    const shown = new Set<string>();
    for (const e of [...visibleActive, ...visibleArchived]) if (e.agent) shown.add(e.agent.id);
    // Conversations only: a worker's task prompt is not something the person said.
    const listed = new Set<string>();
    for (const e of [...activeEntries, ...archivedEntries]) if (e.agent) listed.add(e.agent.id);
    return contentRows(content.hits, shown).filter((row) => {
      const agent = agentById.get(row.agentId);
      return listed.has(row.agentId) && (machineFilter === "all" || (agent ? agentMachineKey(agent) : CENTRE_MACHINE) === machineFilter);
    });
  }, [content, q, visibleActive, visibleArchived, activeEntries, archivedEntries, agentById, machineFilter]);
  const contentPending = [...q].length >= 2 && content?.query !== q;

  // ---- What a row's menu and dragging do. ----
  const [toast, setToast] = useState<Toast | null>(null);
  const toastTimer = useRef<number | undefined>(undefined);
  const say = useCallback((next: Toast) => {
    window.clearTimeout(toastTimer.current);
    setToast(next);
    toastTimer.current = window.setTimeout(() => setToast(null), next.undo ? 6000 : 3200);
  }, []);
  useEffect(() => () => window.clearTimeout(toastTimer.current), []);

  const [editing, setEditing] = useState<string | null>(null);
  const [menu, setMenu] = useState<{ entry: ConvEntry; anchor: MenuAnchor | null } | null>(null);
  const closeMenu = useCallback(() => setMenu(null), []);

  const rename = (entry: ConvEntry, title: string) => {
    setEditing(null);
    const done = entry.kind === "work" ? api.renameWork(entry.id, title) : api.setTopic(entry.id, title);
    done.then(
      () => (entry.kind === "work" ? works.reload() : agents.reload()),
      (err) => say({ text: `没能重命名：${errorText(err)}` }),
    );
  };
  const move = (entry: ConvEntry, path: string | null, name: string) => {
    const hubHome = hubInfo.data?.home;
    if (path === null && !hubHome) {
      say({ text: "没能移出项目：还不知道 hub 的目录" });
      return;
    }
    api.setAgentCwd(entry.id, path ?? ownChatDir(hubHome!, entry.id)).then(
      () => {
        agents.reload();
        say({ text: path === null ? `「${entry.title}」已移出项目` : `「${entry.title}」已移到 ${name}` });
      },
      (err) => say({ text: `没能移动「${entry.title}」：${errorText(err)}` }),
    );
  };
  const archive = (entry: ConvEntry, archived: boolean) => {
    const set = (on: boolean) => api.archiveAgent(entry.id, on).then(() => agents.reload());
    set(archived).then(
      () =>
        say(
          archived
            ? {
                text: `「${entry.title}」已归档`,
                undo: () => {
                  setToast(null);
                  set(false).catch((err) => say({ text: `没能恢复：${errorText(err)}` }));
                },
              }
            : { text: `「${entry.title}」已恢复` },
        ),
      (err) => say({ text: `没能${archived ? "归档" : "恢复"}：${errorText(err)}` }),
    );
  };
  /** 上移 / 下移 within the row's group, and 分组上移 / 分组下移 for a project group, where there is room. */
  const orderFor = (entry: ConvEntry): MenuActions["order"] => {
    const key = rowKey(entry);
    const isPinned = pinned.has(entry.pin);
    const rows = (isPinned ? groups.pinned : groups.projects.find((g) => g.rows.some((r) => rowKey(r) === key))?.rows) ?? [];
    const shownRows = rows.map(rowKey);
    const shownGroups = groups.projects.map((g) => g.key);
    // Keys of conversations that are gone (archived, deleted) drop out of the order as it is written.
    const known = new Set(activeEntries.map(rowKey));
    const rowStep = (by: -1 | 1) => {
      const next = moveKey(shownRows, [...rowOrderSet].filter((k) => known.has(k)), key, by);
      return next ? () => rowOrder.replace(next) : undefined;
    };
    const groupStep = (by: -1 | 1) => {
      const next = isPinned ? null : moveKey(shownGroups, [...groupOrderSet], entry.projectKey, by);
      return next ? () => groupOrder.replace(next) : undefined;
    };
    return { up: rowStep(-1), down: rowStep(1), groupUp: groupStep(-1), groupDown: groupStep(1) };
  };
  const actionsFor = (entry: ConvEntry): MenuActions => ({
    rename: () => setEditing(rowKey(entry)),
    togglePin: () => togglePinned(entry.pin),
    move: (path, name) => move(entry, path, name),
    archive: (on) => archive(entry, on),
    order: entry.archived ? undefined : orderFor(entry),
  });

  const [dragging, setDragging] = useState<ConvEntry | null>(null);
  const [dropKey, setDropKey] = useState<string | null>(null);
  const endDrag = () => {
    setDragging(null);
    setDropKey(null);
  };
  /** Drop handlers for the group of project `key` at `path` ("" = 不在项目里). */
  const dropOn = (key: string, path: string, name: string) => ({
    active: dropKey === key,
    over: (e: DragEvent) => {
      if (!dragging || !dropMoves(dragging, key) || !e.dataTransfer.types.includes(DRAG_TYPE)) return;
      e.preventDefault();
      e.dataTransfer.dropEffect = "move";
      if (dropKey !== key) setDropKey(key);
    },
    leave: (e: DragEvent) => {
      if (e.currentTarget.contains(e.relatedTarget as Node | null)) return;
      setDropKey((k) => (k === key ? null : k));
    },
    drop: (e: DragEvent) => {
      e.preventDefault();
      const entry = dragging;
      endDrag();
      if (entry && dropMoves(entry, key)) move(entry, key ? path : null, name);
    },
  });

  const isSelected = (entry: ConvEntry) =>
    (entry.kind === "agent" && section === "s" && activeId === entry.id) || (entry.kind === "work" && section === "work" && activeId === entry.id);
  const renderRow = (entry: ConvEntry) => (
    <ConvRow
      key={rowKey(entry)}
      entry={entry}
      selected={isSelected(entry)}
      waiting={!entry.archived && Boolean(entry.agent && waitingAgents.has(entry.agent.id))}
      pinned={pinned.has(entry.pin)}
      editing={editing === rowKey(entry)}
      onMenu={(e, anchor) => setMenu({ entry: e, anchor })}
      onRename={rename}
      onEndRename={() => setEditing(null)}
      onDragStart={setDragging}
      onDragEnd={endDrag}
    />
  );

  const showSearch = searchOpen || !!query;
  const offline = connStatus !== "connected";
  const nothing = visibleActive.length === 0 && hitRows.length === 0 && !contentPending;

  return (
    <>
      <div className="ca-conv-head">
        <h2 className="ca-conv-title">对话</h2>
        <button
          type="button"
          className={`v3-ib ca-conv-search-toggle ${showSearch ? "on" : ""}`}
          onClick={() => {
            if (showSearch) setQuery("");
            else setFocusAsk((n) => n + 1);
            setSearchOpen(!showSearch);
          }}
          title={showSearch ? "取消" : "搜索"}
          aria-label={showSearch ? "取消搜索" : "搜索对话"}
          aria-expanded={showSearch}
        >
          {showSearch ? <X size={18} /> : <Search size={18} />}
        </button>
        <button
          type="button"
          className="v3-ib"
          onClick={() => {
            selectWorkspace("");
            navigate("new");
          }}
          title="新对话"
          aria-label="新对话"
        >
          <Plus size={18} />
        </button>
      </div>

      <div className={`ca-conv-controls ${showSearch ? "open" : ""}`}>
        <label className="ca-conv-search-box">
          <Search size={15} aria-hidden="true" />
          <input
            ref={searchInput}
            type="search"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Escape") {
                setQuery("");
                setSearchOpen(false);
              }
            }}
            placeholder="搜索标题和内容"
            aria-label="搜索对话的标题和内容"
          />
        </label>
        {remoteNodes.length > 0 && (
          <div className="ca-filter-pills" role="group" aria-label="机器">
            {[
              { key: "all", label: "全部" },
              { key: CENTRE_MACHINE, label: hubLabel },
              ...remoteNodes.map((n) => ({ key: n.id, label: n.name })),
            ].map((m) => (
              <button
                key={m.key}
                type="button"
                className={`ca-filter-pill ${machineFilter === m.key ? "active" : ""}`}
                aria-pressed={machineFilter === m.key}
                onClick={() => setMachineFilter(m.key)}
              >
                {m.label}
              </button>
            ))}
          </div>
        )}
      </div>

      {offline && (
        <a href="#/settings/connection" className="ca-conv-offline" title="打开连接设置">
          <span className="v3-dot back" aria-hidden="true" />
          {connStatus === "connecting" ? "连接中" : "离线"}
        </a>
      )}

      <div className="ca-conv-scroll">
        {!agents.data ? (
          <p className="ca-conv-empty">读取中</p>
        ) : nothing ? (
          <p className="ca-conv-empty">{q || machineFilter !== "all" ? "没有匹配的对话" : "还没有对话"}</p>
        ) : (
          <>
            {groups.pinned.length > 0 && (
              <Group
                head={
                  <>
                    <PinIcon filled />
                    置顶
                  </>
                }
              >
                {groups.pinned.map(renderRow)}
              </Group>
            )}
            {groups.projects.map((g) => (
              <Group key={g.key || "__chats"} head={g.name || "不在项目里"} drop={dragging ? dropOn(g.key, g.rows[0]?.projectPath ?? "", g.name) : undefined}>
                {g.rows.map(renderRow)}
              </Group>
            ))}
            {/* While dragging, a conversation in a project can always be dropped out of it. */}
            {dragging && dragging.projectKey && !groups.projects.some((g) => g.key === "") && (
              <Group head="不在项目里" drop={dropOn("", "", "")}>
                <p className="ca-conv-drop-hint">拖到这里移出项目</p>
              </Group>
            )}
          </>
        )}

        {q && (hitRows.length > 0 || (contentPending && !nothing)) && (
          <section className="ca-conv-group ca-hits" aria-busy={contentPending}>
            <h3 className="v3-gh">内容里有{contentPending ? <span className="ca-hits-wait">搜索中</span> : null}</h3>
            {hitRows.map((row) => (
              <ContentHit key={row.agentId} row={row} terms={terms} agent={agentById.get(row.agentId)} />
            ))}
          </section>
        )}

        {visibleArchived.length > 0 && (
          <section className="ca-conv-group">
            <button type="button" className="v3-gh ca-archived-toggle" onClick={() => setShowArchived((v) => !v)} aria-expanded={showArchived}>
              {showArchived ? <ChevronDown size={14} /> : <ChevronRight size={14} />}
              已归档 {visibleArchived.length}
            </button>
            {showArchived && visibleArchived.map(renderRow)}
          </section>
        )}
      </div>

      {toast && (
        <div className="ca-conv-toast" role="status">
          <span className="ca-conv-toast-text">{toast.text}</span>
          {toast.undo && (
            <button type="button" className="ca-conv-toast-undo" onClick={toast.undo}>
              撤销
            </button>
          )}
        </div>
      )}

      {menu && (
        <ConvRowMenu
          anchor={menu.anchor}
          row={{ ...menu.entry, pinned: pinned.has(menu.entry.pin) }}
          actions={actionsFor(menu.entry)}
          close={closeMenu}
        />
      )}
    </>
  );
}
