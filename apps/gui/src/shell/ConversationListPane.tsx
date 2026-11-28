import { useMemo, useState } from "react";
import { ChevronDown, ChevronRight, Plus, Search } from "lucide-react";
import type { Agent } from "@bindings/Agent";
import type { Work } from "@bindings/Work";
import { useDelivery, useUnread } from "../activity";
import { Avatar, VendorMark, agentTone, ago, displayName, sessionLabel, useAgents, vendorName } from "../components";
import { useConnectionStatus, useHubInfo, useWorks } from "../hub";
import { useFeatureSupport } from "../lib/features";
import { CENTRE_MACHINE } from "../lib/sidebarTree";
import { prettyModel } from "../lib/models";
import { useRemoteSnapshot } from "../lib/useRemoteSnapshot";
import { agentMachineKey, isRemoteNodeId, useNodes } from "../nodes";
import { useQuestions } from "../questions";
import { navigate, useRoute } from "../router";
import { isConversation, selectWorkspace, wsName } from "../workspace";

type ConvEntry =
  | {
      kind: "work";
      id: string;
      title: string;
      subtitle: string;
      machineKey: string;
      machineLabel: string;
      updatedAt: string;
      lead?: Agent;
    }
  | {
      kind: "agent";
      id: string;
      title: string;
      subtitle: string;
      machineKey: string;
      machineLabel: string;
      updatedAt: string;
      agent: Agent;
      modelLabel: string;
    };

function ConvRowInner({
  entry,
  selected,
  waiting,
  unreadKind,
}: {
  entry: ConvEntry;
  selected: boolean;
  waiting: boolean;
  unreadKind?: "done" | "error";
}) {
  const delivery = useDelivery(entry.kind === "agent" ? entry.agent.id : (entry.lead?.id ?? ""));
  const liveAgent = entry.kind === "agent" ? entry.agent : entry.lead;
  const busy = delivery ? delivery.state !== "idle" : liveAgent?.status === "running";
  const tone = liveAgent ? agentTone(busy ? "running" : liveAgent.status) : { color: "ok" as const };
  const isError = unreadKind === "error" || liveAgent?.status === "error";

  return (
    <button
      type="button"
      className={`ca-conv-row ${selected ? "selected" : ""}`}
      onClick={() => navigate(entry.kind === "work" ? "work" : "s", entry.id)}
    >
      {liveAgent ? (
        <Avatar agent={liveAgent} size={32} status />
      ) : (
        <span className={`dot ${tone.color}`} style={{ marginTop: 8 }} />
      )}
      <div className="ca-conv-body">
        <div className="ca-conv-top">
          <span className="ca-conv-name">{entry.title}</span>
          {waiting ? (
            <span className="chip small warn">待确认</span>
          ) : (isError || unreadKind) ? (
            <span className={`ca-unread-dot ${isError ? "danger" : ""}`} aria-label="未读" />
          ) : (
            <span className="ca-conv-time">{ago(entry.updatedAt)}</span>
          )}
        </div>
        <div className="ca-conv-sub">{entry.subtitle || "新会话"}</div>
        <div className="ca-conv-meta">
          <span className="ca-conv-where">
            {entry.kind === "work" ? "工作组 · " : ""}
            {entry.machineLabel}
          </span>
          {liveAgent && liveAgent.plugin !== "external" && (
            <span
              className="ca-conv-agent"
              title={`Agent CLI：${vendorName(liveAgent.plugin)}${entry.kind === "agent" && entry.modelLabel ? ` · ${entry.modelLabel}` : ""}`}
            >
              <VendorMark plugin={liveAgent.plugin} size={11} />
              <span className="ca-conv-agent-name">{vendorName(liveAgent.plugin)}</span>
              {entry.kind === "agent" && entry.modelLabel && (
                <span className="ca-conv-model">· {entry.modelLabel}</span>
              )}
            </span>
          )}
        </div>
      </div>
    </button>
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
  const unread = useUnread();
  const connStatus = useConnectionStatus();
  const snap = useRemoteSnapshot();

  const [query, setQuery] = useState("");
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
    const nodeNameByKey = new Map<string, string>();
    nodeNameByKey.set(CENTRE_MACHINE, hubLabel);
    for (const n of remoteNodes) {
      nodeNameByKey.set(n.id, n.name);
      nodeNameByKey.set(n.name, n.name);
    }

    const active: ConvEntry[] = [];
    const archived: ConvEntry[] = [];

    for (const w of works.data ?? []) {
      const lead = byId.get(w.lead);
      const mKey = lead ? agentMachineKey(lead) : CENTRE_MACHINE;
      active.push({
        kind: "work",
        id: w.id,
        title: w.title || wsName(w.repo) || "工作组",
        subtitle: wsName(w.repo) || w.repo,
        machineKey: mKey,
        machineLabel: nodeNameByKey.get(mKey) ?? (isRemoteNodeId(mKey) ? mKey : hubLabel),
        updatedAt: w.updated_at || w.created_at,
        lead,
      });
    }

    for (const a of allAgents) {
      if (workLeadIds.has(a.id)) continue;
      if (!isConversation(a, byId) && !waitingAgents.has(a.id)) continue;
      const mKey = agentMachineKey(a);
      const dir = wsName(a.home || a.cwd);
      const title = sessionLabel(a) || displayName(a);
      const entry: ConvEntry = {
        kind: "agent",
        id: a.id,
        title,
        subtitle: a.topic || dir || prettyModel(a.model ?? ""),
        machineKey: mKey,
        machineLabel: nodeNameByKey.get(mKey) ?? (isRemoteNodeId(mKey) ? mKey : hubLabel),
        updatedAt: a.created_at,
        agent: a,
        modelLabel: a.model ? prettyModel(a.model) : "",
      };
      if (a.archived_at) archived.push(entry);
      else active.push(entry);
    }

    active.sort((a, b) => Date.parse(b.updatedAt) - Date.parse(a.updatedAt));
    archived.sort((a, b) => Date.parse(b.updatedAt) - Date.parse(a.updatedAt));
    return { activeEntries: active, archivedEntries: archived };
  }, [agents.data, works.data, remoteNodes, hubLabel, waitingAgents]);

  const filterFn = (entry: ConvEntry) => {
    if (machineFilter !== "all" && entry.machineKey !== machineFilter) return false;
    const q = query.trim().toLowerCase();
    if (!q) return true;
    return (
      entry.title.toLowerCase().includes(q) ||
      entry.subtitle.toLowerCase().includes(q) ||
      entry.machineLabel.toLowerCase().includes(q) ||
      (entry.kind === "agent" &&
        (entry.modelLabel.toLowerCase().includes(q) || vendorName(entry.agent.plugin).toLowerCase().includes(q)))
    );
  };

  const visibleActive = activeEntries.filter(filterFn);
  const visibleArchived = archivedEntries.filter(filterFn);

  const connTone = connStatus === "connected" ? "ok" : connStatus === "connecting" ? "warn" : "danger";
  const connText =
    connStatus !== "connected"
      ? connStatus === "connecting"
        ? "连接中"
        : "离线"
      : snap?.linkStatus?.kind === "p2p"
        ? "P2P"
        : snap?.linkStatus?.kind === "relay"
          ? "中继"
          : snap?.pairing?.mode === "direct"
            ? "直连"
            : "在线";

  return (
    <>
      <div className="ca-conv-head">
        <div className="ca-conv-title-wrap">
          <h2 className="ca-conv-title">对话</h2>
          <a
            href="#/settings/connection"
            className={`ca-conn-pill ${connTone}`}
            title={`连接状态：${connStatus}`}
          >
            <span className={`dot ${connTone} ${connStatus === "connecting" ? "pulse" : ""}`} />
            <span>{connText}</span>
          </a>
        </div>
        <button
          type="button"
          className="primary small"
          onClick={() => {
            selectWorkspace("");
            navigate("new");
          }}
          aria-label="新建会话"
        >
          <Plus size={14} />
          新建
        </button>
      </div>

      <div className="ca-conv-controls">
        <label className="ca-conv-search-box">
          <Search size={14} aria-hidden="true" />
          <input
            type="search"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="搜索对话、目录或模型…"
            aria-label="搜索对话"
          />
        </label>
        {remoteNodes.length > 0 && (
          <div className="ca-filter-pills" role="tablist" aria-label="按机器筛选">
            <button
              type="button"
              className={`ca-filter-pill ${machineFilter === "all" ? "active" : ""}`}
              onClick={() => setMachineFilter("all")}
            >
              全部
            </button>
            <button
              type="button"
              className={`ca-filter-pill ${machineFilter === CENTRE_MACHINE ? "active" : ""}`}
              onClick={() => setMachineFilter(CENTRE_MACHINE)}
            >
              {hubLabel}
            </button>
            {remoteNodes.map((n) => (
              <button
                key={n.id}
                type="button"
                className={`ca-filter-pill ${machineFilter === n.id ? "active" : ""}`}
                onClick={() => setMachineFilter(n.id)}
              >
                {n.name}
              </button>
            ))}
          </div>
        )}
      </div>

      <div className="ca-conv-scroll">
        {!agents.data ? (
          <div className="muted small" style={{ padding: "24px 12px", textAlign: "center" }}>
            读取对话列表…
          </div>
        ) : visibleActive.length === 0 ? (
          <div className="muted small" style={{ padding: "28px 14px", textAlign: "center" }}>
            {query.trim() || machineFilter !== "all" ? "没有匹配的对话" : "还没有对话，点击右上角「新建」开始"}
          </div>
        ) : (
          visibleActive.map((entry) => {
            const selected =
              (entry.kind === "agent" && section === "s" && activeId === entry.id) ||
              (entry.kind === "work" && section === "work" && activeId === entry.id);
            const targetId = entry.kind === "agent" ? entry.id : (entry.lead?.id ?? "");
            return (
              <ConvRowInner
                key={`${entry.kind}:${entry.id}`}
                entry={entry}
                selected={selected}
                waiting={Boolean(targetId && waitingAgents.has(targetId))}
                unreadKind={targetId ? unread[targetId]?.kind : undefined}
              />
            );
          })
        )}

        {visibleArchived.length > 0 && (
          <>
            <button
              type="button"
              className="ghost small ca-archived-toggle"
              onClick={() => setShowArchived((v) => !v)}
            >
              {showArchived ? <ChevronDown size={13} /> : <ChevronRight size={13} />}
              已归档（{visibleArchived.length}）
            </button>
            {showArchived &&
              visibleArchived.map((entry) => (
                <ConvRowInner
                  key={`archived:${entry.id}`}
                  entry={entry}
                  selected={section === "s" && activeId === entry.id}
                  waiting={false}
                />
              ))}
          </>
        )}
      </div>
    </>
  );
}
