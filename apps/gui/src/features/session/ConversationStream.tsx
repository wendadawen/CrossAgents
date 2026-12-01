import { useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import type { Agent } from "@bindings/Agent";
import type { Handoff } from "@bindings/Handoff";
import type { ModelSwitch } from "@bindings/ModelSwitch";
import type { RunDetail } from "@bindings/RunDetail";
import type { TranscriptTurn } from "@bindings/TranscriptTurn";
import { AgentImageContext, FileScopeProvider, displayName, useFileScope, useWorkGroupMembers } from "../../components";
import { HandoffLine } from "../../handoff";
import { inConversation } from "../../lib/conversation";
import type { SegmentMark } from "../../lib/segments";
import { chatTitleOf, goesByName } from "../../lib/workGroup";
import type { WorkDecision } from "../../lib/workNotes";
import { ScrollThumb } from "../../scrollthumb";
import { TurnMap, type MapEntry } from "../../turnmap";
import { RoundDivider, SegmentDivider, SwitchNote, WorkNote, type RoundMark } from "./ConversationNotes";
import { TurnRow } from "./TurnRow";
import { HISTORY_PAGE, byTime } from "./model";
import { CwdContext, Follow } from "./sessionContext";

const findTurn = (element: HTMLElement, id: string) =>
  element.querySelector<HTMLElement>(`[data-turn="${CSS.escape(id)}"]`);

/**
 * Scrollable conversation stream with history paging, bottom-follow tracking, jump-to-message /
 * jump-to-segment support, and chronological merging of turns and orchestration notes.
 */
export function ConversationStream({
  agent,
  turns,
  switches,
  handoffs,
  works = [],
  agents,
  tree,
  top,
  rounds,
  segments,
  focusMessageId,
  focusSegment,
  hasMore = false,
  olderCount = 0,
  fetchEarlier,
  onSendNow,
  onWithdraw,
  children,
}: {
  agent: Agent;
  turns: TranscriptTurn[];
  hasMore?: boolean;
  olderCount?: number;
  fetchEarlier?: (all?: boolean) => Promise<TranscriptTurn[]>;
  switches: ModelSwitch[];
  handoffs: Handoff[];
  works?: WorkDecision[];
  agents: Agent[];
  tree: RunDetail[];
  top?: ReactNode;
  rounds?: RoundMark[];
  segments?: SegmentMark[];
  focusMessageId?: string;
  focusSegment?: string;
  onSendNow: (messageId: string) => Promise<unknown>;
  onWithdraw: (messageId: string) => Promise<unknown>;
  children?: ReactNode;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const stick = useRef(true);
  const [firstTurn, setFirstTurn] = useState<string>();
  const pendingScroll = useRef<{ id: string; offset?: number }>(null);
  const remembered = firstTurn ? turns.findIndex((turn) => turn.message_id === firstTurn) : -1;
  const first = remembered >= 0 ? remembered : Math.max(0, turns.length - HISTORY_PAGE);
  const visible = first ? turns.slice(first) : turns;
  const follow = useMemo(() => ({ el: ref, stick }), []);
  const outerScope = useFileScope();
  const fileScope = useMemo(() => outerScope ?? { kind: "agent" as const, agent: agent.id }, [outerScope, agent.id]);
  const asked = turns.filter((turn) => !turn.from);
  const key = asked.map((t) => t.message_id).join(",");
  const entries = useMemo<MapEntry[]>(() => asked.map((t) => ({ id: t.message_id, text: t.input })), [key]);
  const notes = [
    ...switches,
    ...handoffs,
    ...works,
    ...(rounds ?? []).map((round) => ({ ...round, round_id: round.id })),
    ...(segments ?? []).map((segment) => ({ ...segment, segment_id: `${segment.id}:${segment.role}` })),
  ];
  const named = goesByName(agent, useWorkGroupMembers());

  const [fetching, setFetching] = useState<"idle" | "loading" | "failed">("idle");
  const fetchingRef = useRef(false);

  function loadEarlier(askedLoad = false) {
    const el = ref.current;
    if (!el || pendingScroll.current || fetchingRef.current) return;
    if (first === 0) {
      if (hasMore && fetchEarlier && (askedLoad || fetching !== "failed")) fetchOlder();
      return;
    }
    const id = turns[first].message_id;
    const anchor = findTurn(el, id);
    if (!anchor) return;
    stick.current = false;
    pendingScroll.current = { id, offset: anchor.getBoundingClientRect().top - el.getBoundingClientRect().top };
    setFirstTurn(turns[Math.max(0, first - HISTORY_PAGE)].message_id);
  }

  function fetchOlder() {
    const id = turns[0]?.message_id;
    if (!id || !fetchEarlier) return;
    fetchingRef.current = true;
    setFetching("loading");
    stick.current = false;
    fetchEarlier().then(
      (older) => {
        fetchingRef.current = false;
        setFetching("idle");
        const shown = older.find(inConversation);
        const el = ref.current;
        const anchor = el && findTurn(el, id);
        if (!shown || !el || !anchor) return;
        pendingScroll.current = { id, offset: anchor.getBoundingClientRect().top - el.getBoundingClientRect().top };
        setFirstTurn(shown.message_id);
      },
      () => {
        fetchingRef.current = false;
        setFetching("failed");
      },
    );
  }

  function jumpTo(id: string) {
    const el = ref.current;
    if (!el) return;
    stick.current = false;
    const target = findTurn(el, id);
    if (target) {
      target.scrollIntoView({ block: "start", behavior: "smooth" });
      target.classList.remove("turn-flash");
      void target.offsetWidth;
      target.classList.add("turn-flash");
      return;
    }
    const index = turns.findIndex((turn) => turn.message_id === id);
    if (index < 0) return;
    pendingScroll.current = { id };
    setFirstTurn(turns[Math.max(0, index - 10)].message_id);
  }

  const jumpedRef = useRef<string | undefined>(undefined);
  const askedAllFor = useRef<string | undefined>(undefined);
  useEffect(() => {
    if (!focusMessageId || jumpedRef.current === focusMessageId) return;
    if (!turns.some((t) => t.message_id === focusMessageId)) {
      if (hasMore && fetchEarlier && askedAllFor.current !== focusMessageId) {
        askedAllFor.current = focusMessageId;
        void fetchEarlier(true).catch(() => {});
      }
      return;
    }
    jumpedRef.current = focusMessageId;
    jumpTo(focusMessageId);
  }, [focusMessageId, turns]);

  const segmentDone = useRef<string | undefined>(undefined);
  useEffect(() => {
    const mark = focusSegment ? segments?.find((m) => m.id === focusSegment) : undefined;
    if (!mark || segmentDone.current === focusSegment) return;
    const el = ref.current?.querySelector<HTMLElement>(`[data-segment="${CSS.escape(mark.id)}"]`);
    if (el) {
      segmentDone.current = focusSegment;
      stick.current = false;
      el.scrollIntoView({ block: "start" });
      el.classList.remove("turn-flash");
      void el.offsetWidth;
      el.classList.add("turn-flash");
      return;
    }
    if (hasMore && fetchEarlier && (!turns.length || turns[0].sent_at > mark.at)) {
      if (askedAllFor.current !== `segment:${mark.id}`) {
        askedAllFor.current = `segment:${mark.id}`;
        void fetchEarlier(true).catch(() => {});
      }
      return;
    }
    const index = turns.findIndex((t) => t.sent_at >= mark.at);
    if (index >= 0 && index < first) setFirstTurn(turns[Math.max(0, index - 1)].message_id);
  }, [focusSegment, segments, turns, first]);

  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const pending = pendingScroll.current;
    if (pending) {
      pendingScroll.current = null;
      const target = findTurn(el, pending.id);
      if (!target) return;
      if (pending.offset === undefined) {
        target.scrollIntoView({ block: "start" });
        target.classList.remove("turn-flash");
        void target.offsetWidth;
        target.classList.add("turn-flash");
      } else {
        el.scrollTop += target.getBoundingClientRect().top - el.getBoundingClientRect().top - pending.offset;
      }
    } else if (stick.current && el.scrollHeight - el.scrollTop - el.clientHeight >= 1) {
      el.scrollTop = el.scrollHeight;
    }
  });

  return (
    <div className="convo-wrap">
      <div
        className="convo"
        ref={ref}
        onScroll={(e) => {
          const el = e.currentTarget;
          stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 60;
          if (!stick.current && el.scrollTop < 24) loadEarlier();
        }}
      >
        <div className="convo-inner">
          {top}
          {(first > 0 || hasMore) && (
            <button
              type="button"
              className="ghost small conversation-earlier"
              onClick={() => loadEarlier(true)}
              disabled={fetching === "loading"}
            >
              {fetching === "loading"
                ? "正在加载更早的消息…"
                : fetching === "failed"
                  ? "没能加载更早的消息，点这里重试"
                  : `加载更早的消息（还有 ${first + olderCount} 回合）`}
            </button>
          )}
          {turns.length === 0 && !top && (
            <div className="empty">
              <h1>{named ? `和 ${displayName(agent)} 开始对话` : chatTitleOf(agent)}</h1>
              <p>
                <code title={agent.model ? `${agent.plugin}/${agent.model}` : agent.plugin}>{agent.cwd}</code>
              </p>
            </div>
          )}
          <FileScopeProvider value={fileScope}>
            <AgentImageContext.Provider value={agent.id}>
              <CwdContext.Provider value={agent.cwd}>
                <Follow.Provider value={follow}>
                  {byTime(visible, first ? notes.filter((note) => note.at >= visible[0].sent_at) : notes).map((x) =>
                    "message_id" in x ? (
                      <TurnRow
                        key={x.message_id}
                        turn={x}
                        agent={agent}
                        agents={agents}
                        tree={tree}
                        onSendNow={onSendNow}
                        onWithdraw={onWithdraw}
                      />
                    ) : "round_id" in x ? (
                      <RoundDivider key={x.round_id} round={x} />
                    ) : "segment_id" in x ? (
                      <SegmentDivider key={x.segment_id} segment={x} />
                    ) : "task_key" in x ? (
                      <HandoffLine key={x.id} handoff={x} agents={agents} />
                    ) : "run_id" in x ? (
                      <WorkNote key={x.id} work={x} />
                    ) : (
                      <SwitchNote key={x.at} change={x} />
                    ),
                  )}
                </Follow.Provider>
              </CwdContext.Provider>
            </AgentImageContext.Provider>
          </FileScopeProvider>
          {children}
        </div>
      </div>
      <ScrollThumb scroller={ref} />
      <TurnMap scroller={ref} entries={entries} onJump={jumpTo} />
    </div>
  );
}
