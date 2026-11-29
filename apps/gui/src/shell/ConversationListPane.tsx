import { useMemo, useState, type ReactNode } from "react";
import { ChevronDown, ChevronRight, Plus, Search, X } from "lucide-react";
import type { Agent } from "@bindings/Agent";
import type { Work } from "@bindings/Work";
import { useDelivery, useUnread } from "../activity";
import { Avatar, displayName, sessionLabel, useAgents, vendorName } from "../components";
import { useConnectionStatus, useHubInfo, useWorks } from "../hub";
import { useFeatureSupport } from "../lib/features";
import { listTime } from "../lib/listTime";
import { prettyModel } from "../lib/models";
import { pinKey, togglePinned, usePinned } from "../lib/pins";
import { CENTRE_MACHINE } from "../lib/sidebarTree";
import { agentMachineKey, isRemoteNodeId, useNodes } from "../nodes";
import { useQuestions } from "../questions";
import { navigate, useRoute } from "../router";
import { isConversation, projectOf, selectWorkspace, wsName } from "../workspace";

/** One row of the list: a conversation, or a work group (shown by its lead). */
type ConvEntry = {
  kind: "work" | "agent";
  id: string;
  title: string;
  /** The project it belongs to; "" for a conversation outside any project. */
  project: string;
  /** Extra words the search matches: model, vendor, machine. */
  searchText: string;
  machineKey: string;
  updatedAt: string;
  /** Whose face the row shows and whose state it reports. */
  agent?: Agent;
  pin: string;
};

/** The 15px pin used on rows and in the 置顶 head; `filled` once pinned. */
export function PinIcon({ filled = false, size = 15 }: { filled?: boolean; size?: number }) {
  return (
    <svg className="ca-pin-icon" width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={1.8} strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d="M9 4h6l-1 5 3 3v2H7v-2l3-3z" fill={filled ? "currentColor" : "none"} />
      <path d="M12 14v6" />
    </svg>
  );
}

function ConvRow({ entry, selected, waiting, pinned }: { entry: ConvEntry; selected: boolean; waiting: boolean; pinned: boolean }) {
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
  return (
    <div className={`ca-conv-row ${selected ? "selected" : ""}`}>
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
      <button type="button" className="v3-ib sm ca-conv-pin" onClick={() => togglePinned(entry.pin)} title={pinWord} aria-label={`${pinWord}：${entry.title}`}>
        <PinIcon filled={pinned} />
      </button>
    </div>
  );
}

function Group({ head, children }: { head: ReactNode; children: ReactNode }) {
  return (
    <section className="ca-conv-group">
      <h3 className="v3-gh">{head}</h3>
      {children}
    </section>
  );
}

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

  const [query, setQuery] = useState("");
  const [searchOpen, setSearchOpen] = useState(false);
  const [machineFilter, setMachineFilter] = useState<string>("all");
  const [showArchived, setShowArchived] = useState(false);

  const hubLabel = hubInfo.data?.machine?.hostname || "中心电脑";
  const remoteNodes = (nodes.data ?? []).filter((n) => !n.local);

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
        searchText: ["工作组", machineName(mKey), lead ? vendorName(lead.plugin) : ""].join(" "),
        machineKey: mKey,
        updatedAt: w.updated_at || w.created_at,
        agent: lead,
        pin: pinKey.work(w.id),
      });
    }

    for (const a of allAgents) {
      if (workLeadIds.has(a.id)) continue;
      if (!isConversation(a, byId) && !waitingAgents.has(a.id)) continue;
      const mKey = agentMachineKey(a);
      const entry: ConvEntry = {
        kind: "agent",
        id: a.id,
        title: sessionLabel(a) || displayName(a),
        project: projectOf(a) ?? "",
        searchText: [a.topic ?? "", displayName(a), a.model ? prettyModel(a.model) : "", vendorName(a.plugin), machineName(mKey)].join(" "),
        machineKey: mKey,
        updatedAt: a.created_at,
        agent: a,
        pin: pinKey.session(a.id),
      };
      if (a.archived_at) archived.push(entry);
      else active.push(entry);
    }

    const newest = (a: ConvEntry, b: ConvEntry) => Date.parse(b.updatedAt) - Date.parse(a.updatedAt);
    active.sort(newest);
    archived.sort(newest);
    return { activeEntries: active, archivedEntries: archived };
  }, [agents.data, works.data, remoteNodes, hubLabel, waitingAgents]);

  const q = query.trim().toLowerCase();
  const filterFn = (entry: ConvEntry) => {
    if (machineFilter !== "all" && entry.machineKey !== machineFilter) return false;
    if (!q) return true;
    return [entry.title, entry.project, entry.searchText].some((s) => s.toLowerCase().includes(q));
  };

  const visibleActive = activeEntries.filter(filterFn);
  const visibleArchived = archivedEntries.filter(filterFn);
  const pinnedRows = visibleActive.filter((e) => pinned.has(e.pin));
  // The rest by project, a project placed by its newest conversation (rows come sorted newest first).
  const projects = new Map<string, ConvEntry[]>();
  for (const e of visibleActive) {
    if (pinned.has(e.pin)) continue;
    const list = projects.get(e.project) ?? [];
    list.push(e);
    projects.set(e.project, list);
  }

  const isSelected = (entry: ConvEntry) =>
    (entry.kind === "agent" && section === "s" && activeId === entry.id) || (entry.kind === "work" && section === "work" && activeId === entry.id);
  const renderRow = (entry: ConvEntry) => (
    <ConvRow
      key={`${entry.kind}:${entry.id}`}
      entry={entry}
      selected={isSelected(entry)}
      waiting={Boolean(entry.agent && waitingAgents.has(entry.agent.id))}
      pinned={pinned.has(entry.pin)}
    />
  );

  const showSearch = searchOpen || !!query;
  const offline = connStatus !== "connected";

  return (
    <>
      <div className="ca-conv-head">
        <h2 className="ca-conv-title">对话</h2>
        <button
          type="button"
          className={`v3-ib ca-conv-search-toggle ${showSearch ? "on" : ""}`}
          onClick={() => {
            if (showSearch) setQuery("");
            setSearchOpen(!showSearch);
          }}
          title="搜索"
          aria-label="搜索对话"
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
            type="search"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Escape") {
                setQuery("");
                setSearchOpen(false);
              }
            }}
            placeholder="搜索"
            aria-label="搜索对话"
            autoFocus={searchOpen}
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
        ) : visibleActive.length === 0 ? (
          <p className="ca-conv-empty">{q || machineFilter !== "all" ? "没有匹配的对话" : "还没有对话"}</p>
        ) : (
          <>
            {pinnedRows.length > 0 && (
              <Group
                head={
                  <>
                    <PinIcon filled />
                    置顶
                  </>
                }
              >
                {pinnedRows.map(renderRow)}
              </Group>
            )}
            {[...projects].map(([project, rows]) => (
              <Group key={project || "__chats"} head={project || "独立会话"}>
                {rows.map(renderRow)}
              </Group>
            ))}
          </>
        )}

        {visibleArchived.length > 0 && (
          <section className="ca-conv-group">
            <button type="button" className="v3-gh ca-archived-toggle" onClick={() => setShowArchived((v) => !v)} aria-expanded={showArchived}>
              {showArchived ? <ChevronDown size={14} /> : <ChevronRight size={14} />}
              已归档 {visibleArchived.length}
            </button>
            {showArchived &&
              visibleArchived.map((entry) => (
                <ConvRow key={`archived:${entry.id}`} entry={entry} selected={isSelected(entry)} waiting={false} pinned={pinned.has(entry.pin)} />
              ))}
          </section>
        )}
      </div>
    </>
  );
}
