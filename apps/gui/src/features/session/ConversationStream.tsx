import { useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import type { Agent } from "@bindings/Agent";
import type { Handoff } from "@bindings/Handoff";
import type { RunDetail } from "@bindings/RunDetail";
import type { TimelineEntry } from "@bindings/TimelineEntry";
import { HandoffLine } from "../../views/widgets/handoff";
import { inConversation } from "../../lib/conversation";
import type { SegmentMark } from "../../lib/segments";
import { entryAt, entryKey } from "../../lib/transcriptFold";
import type { WorkDecision } from "../../lib/workNotes";
import { AgentImageContext, FileScopeProvider, useFileScope } from "../../views/widgets/Prose";
import { ScrollThumb } from "../../shell/scrollthumb";
import { TurnMap, type MapEntry } from "../../views/widgets/turnmap";
import {
  ConversationEmpty,
  RoundDivider,
  SegmentDivider,
  SwitchNote,
  TimelineNoticeRow,
  WorkNote,
  type RoundMark,
} from "./ConversationNotes";
import { TurnRow } from "./TurnRow";
import { HISTORY_PAGE, byTime, sessionScroll } from "./model";
import { CwdContext } from "./sessionContext";

type SavedScroll = NonNullable<ReturnType<typeof sessionScroll.load>>;

const findEntry = (element: HTMLElement, id: string) =>
  element.querySelector<HTMLElement>(`[data-entry="${CSS.escape(id)}"]`) ??
  element.querySelector<HTMLElement>(`[data-turn="${CSS.escape(id)}"]`);

function captureScroll(el: HTMLDivElement, stick: boolean): SavedScroll {
  if (stick) return { scrollTop: el.scrollTop, stick: true };
  const containerTop = el.getBoundingClientRect().top;
  const nodes = el.querySelectorAll<HTMLElement>("[data-turn], [data-entry]");
  for (const node of nodes) {
    const rect = node.getBoundingClientRect();
    if (rect.bottom > containerTop) {
      const anchorId = node.dataset.turn ?? node.dataset.entry;
      if (anchorId) {
        return { scrollTop: el.scrollTop, stick: false, anchorId, anchorOffset: rect.top - containerTop };
      }
    }
  }
  return { scrollTop: el.scrollTop, stick: false };
}

/**
 * Scrollable conversation stream backed by the unified `TimelineEntry[]` timeline with
 * history paging, bottom-follow tracking, jump-to-message/segment support, and run annotations.
 */
export function ConversationStream({
  agent,
  entries: rawEntries,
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
  entries: TimelineEntry[];
  hasMore?: boolean;
  olderCount?: number;
  fetchEarlier?: (all?: boolean) => Promise<TimelineEntry[]>;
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
  const innerRef = useRef<HTMLDivElement>(null);
  const initialSaved = !focusMessageId && !focusSegment ? sessionScroll.load(agent.id) : undefined;
  const stick = useRef(initialSaved ? initialSaved.stick : true);
  const pendingRestore = useRef<SavedScroll | null>(initialSaved && !initialSaved.stick ? initialSaved : null);
  const activeAgentRef = useRef(agent.id);
  const scrollRaf = useRef<number | null>(null);
  const entries = useMemo(
    () => rawEntries.filter((entry) => entry.kind !== "turn" || inConversation(entry)),
    [rawEntries],
  );
  const [firstId, setFirstId] = useState<string>();
  const pendingScroll = useRef<{ id: string; offset?: number }>(null);
  const remembered = firstId ? entries.findIndex((entry) => entryKey(entry) === firstId) : -1;
  const first = remembered >= 0 ? remembered : Math.max(0, entries.length - HISTORY_PAGE);
  const visible = first ? entries.slice(first) : entries;
  const outerScope = useFileScope();
  const fileScope = useMemo(() => outerScope ?? { kind: "agent" as const, agent: agent.id }, [outerScope, agent.id]);
  const turns = useMemo(() => entries.filter((e) => e.kind === "turn"), [entries]);
  const asked = turns.filter((turn) => !turn.from);
  const mapKey = asked.map((t) => t.message_id).join(",");
  const mapEntries = useMemo<MapEntry[]>(() => asked.map((t) => ({ id: t.message_id, text: t.input })), [mapKey]);
  const backendHandoffIds = useMemo(
    () => new Set(entries.filter((e) => e.kind === "handoff").map((e) => e.handoff.id)),
    [entries],
  );
  const backendRoundRunIds = useMemo(
    () => new Set(entries.filter((e) => e.kind === "round_started" || e.kind === "round_ended").map((e) => e.run_id)),
    [entries],
  );
  const backendSegmentKeys = useMemo(
    () =>
      new Set(
        entries
          .filter((e) => e.kind === "segment_started" || e.kind === "segment_ended")
          .map((e) => `${e.task_id}:${e.role}`),
      ),
    [entries],
  );
  const notes = [
    ...handoffs.filter((h) => !backendHandoffIds.has(h.id)),
    ...works,
    ...(rounds ?? [])
      .filter((round) => !backendRoundRunIds.has(round.id))
      .map((round) => ({ ...round, round_id: round.id })),
    ...(segments ?? [])
      .filter((segment) => !backendSegmentKeys.has(`${segment.id}:${segment.role}`))
      .map((segment) => ({ ...segment, segment_id: `${segment.id}:${segment.role}` })),
  ];

  const [fetching, setFetching] = useState<"idle" | "loading" | "failed">("idle");
  const fetchingRef = useRef(false);

  function loadEarlier(askedLoad = false) {
    const el = ref.current;
    if (!el || pendingScroll.current || fetchingRef.current) return;
    if (first === 0) {
      if (hasMore && fetchEarlier && (askedLoad || fetching !== "failed")) fetchOlder();
      return;
    }
    const id = entryKey(entries[first]);
    const anchor = findEntry(el, id);
    if (!anchor) return;
    stick.current = false;
    pendingScroll.current = { id, offset: anchor.getBoundingClientRect().top - el.getBoundingClientRect().top };
    setFirstId(entryKey(entries[Math.max(0, first - HISTORY_PAGE)]));
  }

  function fetchOlder() {
    const firstVisible = entries[0];
    if (!firstVisible || !fetchEarlier) return;
    const id = entryKey(firstVisible);
    fetchingRef.current = true;
    setFetching("loading");
    stick.current = false;
    fetchEarlier().then(
      (older) => {
        fetchingRef.current = false;
        setFetching("idle");
        const shown = older.find((e) => e.kind !== "turn" || inConversation(e));
        const el = ref.current;
        const anchor = el && findEntry(el, id);
        if (!shown || !el || !anchor) return;
        pendingScroll.current = { id, offset: anchor.getBoundingClientRect().top - el.getBoundingClientRect().top };
        setFirstId(entryKey(shown));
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
    const target = findEntry(el, id);
    if (target) {
      target.scrollIntoView({ block: "start", behavior: "smooth" });
      target.classList.remove("turn-flash");
      void target.offsetWidth;
      target.classList.add("turn-flash");
      return;
    }
    const index = entries.findIndex((entry) => entryKey(entry) === id);
    if (index < 0) return;
    pendingScroll.current = { id };
    setFirstId(entryKey(entries[Math.max(0, index - 10)]));
  }

  const jumpedRef = useRef<string | undefined>(undefined);
  const askedAllFor = useRef<string | undefined>(undefined);
  useEffect(() => {
    if (!focusMessageId || jumpedRef.current === focusMessageId) return;
    if (!entries.some((e) => e.kind === "turn" && e.message_id === focusMessageId)) {
      if (hasMore && fetchEarlier && askedAllFor.current !== focusMessageId) {
        askedAllFor.current = focusMessageId;
        void fetchEarlier(true).catch(() => {});
      }
      return;
    }
    jumpedRef.current = focusMessageId;
    jumpTo(focusMessageId);
  }, [focusMessageId, entries]);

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
    if (hasMore && fetchEarlier && (!entries.length || entryAt(entries[0]) > mark.at)) {
      if (askedAllFor.current !== `segment:${mark.id}`) {
        askedAllFor.current = `segment:${mark.id}`;
        void fetchEarlier(true).catch(() => {});
      }
      return;
    }
    const index = entries.findIndex((e) => entryAt(e) >= mark.at);
    if (index >= 0 && index < first) setFirstId(entryKey(entries[Math.max(0, index - 1)]));
  }, [focusSegment, segments, entries, first]);

  // Persist scroll position per conversation when switching A -> B -> A.
  useLayoutEffect(() => {
    const el = ref.current;
    if (activeAgentRef.current !== agent.id) {
      if (el && !pendingRestore.current && el.scrollHeight > el.clientHeight) {
        sessionScroll.save(activeAgentRef.current, captureScroll(el, stick.current));
      }
      activeAgentRef.current = agent.id;
      const saved = !focusMessageId && !focusSegment ? sessionScroll.load(agent.id) : undefined;
      stick.current = saved ? saved.stick : true;
      pendingRestore.current = saved && !saved.stick ? saved : null;
    }
    return () => {
      const node = ref.current;
      if (node && !pendingRestore.current && node.scrollHeight > node.clientHeight) {
        sessionScroll.save(agent.id, captureScroll(node, stick.current));
      }
    };
  }, [agent.id, focusMessageId, focusSegment]);

  // Keep pinned to the bottom via ResizeObserver + single rAF so streaming text and live
  // status updates follow smoothly without synchronous layout-reflow thrashing.
  useEffect(() => {
    const inner = innerRef.current;
    if (!inner) return;
    const scheduleBottom = () => {
      if (!stick.current || pendingScroll.current || pendingRestore.current || scrollRaf.current !== null) return;
      scrollRaf.current = requestAnimationFrame(() => {
        scrollRaf.current = null;
        const el = ref.current;
        if (
          el &&
          stick.current &&
          !pendingScroll.current &&
          !pendingRestore.current &&
          el.scrollHeight - el.scrollTop - el.clientHeight >= 1
        ) {
          el.scrollTop = el.scrollHeight;
        }
      });
    };
    scheduleBottom();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(scheduleBottom);
    observer.observe(inner);
    return () => {
      observer.disconnect();
      if (scrollRaf.current !== null) {
        cancelAnimationFrame(scrollRaf.current);
        scrollRaf.current = null;
      }
    };
  }, [agent.id]);

  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const pending = pendingScroll.current;
    if (pending) {
      pendingScroll.current = null;
      pendingRestore.current = null;
      const target = findEntry(el, pending.id);
      if (!target) return;
      if (pending.offset === undefined) {
        target.scrollIntoView({ block: "start" });
        target.classList.remove("turn-flash");
        void target.offsetWidth;
        target.classList.add("turn-flash");
      } else {
        el.scrollTop += target.getBoundingClientRect().top - el.getBoundingClientRect().top - pending.offset;
      }
      return;
    }
    const restore = pendingRestore.current;
    if (restore && visible.length > 0) {
      const anchor = restore.anchorId ? findEntry(el, restore.anchorId) : null;
      const nextTop = sessionScroll.resolveTop(
        restore,
        anchor
          ? {
              currentTop: anchor.getBoundingClientRect().top,
              containerTop: el.getBoundingClientRect().top,
              currentScrollTop: el.scrollTop,
            }
          : undefined,
      );
      el.scrollTop = nextTop;
      stick.current = false;
      pendingRestore.current = null;
    }
  }, [visible, first, focusMessageId, focusSegment]);

  // Never pile pre-page annotations above `visible[0]` when server pagination (`hasMore`) is active.
  const floorAt = (first > 0 || hasMore) && visible[0] ? entryAt(visible[0]) : undefined;
  const shownNotes = floorAt ? notes.filter((note) => note.at >= floorAt) : notes;

  return (
    <div className="convo-wrap">
      <div
        className="convo"
        ref={ref}
        onScroll={(e) => {
          if (pendingRestore.current) return;
          const el = e.currentTarget;
          stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 60;
          sessionScroll.save(agent.id, captureScroll(el, stick.current));
          if (!stick.current && el.scrollTop < 24) loadEarlier();
        }}
      >
        <div className="convo-inner" ref={innerRef}>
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
                  : `加载更早的消息（还有 ${first + olderCount} 条）`}
            </button>
          )}
          {turns.length === 0 && !top && <ConversationEmpty agent={agent} />}
          <FileScopeProvider value={fileScope}>
            <AgentImageContext.Provider value={agent.id}>
              <CwdContext.Provider value={agent.cwd}>
                {byTime(visible, shownNotes).map((x) => {
                  if ("round_id" in x) return <RoundDivider key={x.round_id} round={x} />;
                  if ("segment_id" in x) return <SegmentDivider key={x.segment_id} segment={x} />;
                  if ("task_key" in x) return <HandoffLine key={x.id} handoff={x} agents={agents} />;
                  if (!("kind" in x)) return <WorkNote key={x.id} work={x} runs={tree} />;
                  if (x.kind === "turn") {
                    return (
                      <TurnRow
                        key={x.message_id}
                        turn={x}
                        agent={agent}
                        agents={agents}
                        tree={tree}
                        onSendNow={onSendNow}
                        onWithdraw={onWithdraw}
                      />
                    );
                  }
                  if (x.kind === "notice") {
                    return (
                      <div key={x.id} data-entry={x.id}>
                        <TimelineNoticeRow notice={x} />
                      </div>
                    );
                  }
                  if (x.kind === "model_switch") {
                    return (
                      <div key={x.id} data-entry={x.id}>
                        <SwitchNote change={x} />
                      </div>
                    );
                  }
                  if (x.kind === "handoff") {
                    return (
                      <div key={x.id} data-entry={x.id}>
                        <HandoffLine handoff={x.handoff} agents={agents} />
                      </div>
                    );
                  }
                  if (x.kind === "round_started") {
                    return (
                      <div key={x.id} data-entry={x.id}>
                        <RoundDivider round={{ id: x.run_id, n: x.round, title: x.title, status: "running", at: x.at, edge: "start" }} />
                      </div>
                    );
                  }
                  if (x.kind === "round_ended") {
                    return (
                      <div key={x.id} data-entry={x.id}>
                        <RoundDivider round={{ id: x.run_id, n: x.round, title: x.title, status: x.status, at: x.at, edge: "end" }} />
                      </div>
                    );
                  }
                  if (x.kind === "segment_started") {
                    const role = x.role === "reviewer" ? "reviewer" : "worker";
                    return (
                      <div key={x.id} data-entry={x.id}>
                        <SegmentDivider
                          segment={{
                            id: x.task_id,
                            run_id: x.run_id,
                            key: x.key,
                            title: x.title,
                            role,
                            at: x.at,
                            edge: "start",
                            word: { tone: "act", word: role === "reviewer" ? "检查中" : "进行中", detail: "" },
                          }}
                        />
                      </div>
                    );
                  }
                  const role = x.role === "reviewer" ? "reviewer" : "worker";
                  const ok = x.status === "merged" || x.status === "passed";
                  return (
                    <div key={x.id} data-entry={x.id}>
                      <SegmentDivider
                        segment={{
                          id: x.task_id,
                          run_id: x.run_id,
                          key: x.key,
                          title: x.title,
                          role,
                          at: x.at,
                          edge: "end",
                          word: {
                            tone: ok ? "ok" : "back",
                            word:
                              x.status === "merged"
                                ? "完成"
                                : x.status === "passed"
                                  ? "已通过"
                                  : x.status === "failed"
                                    ? "失败"
                                    : "已结束",
                            detail: "",
                          },
                        }}
                      />
                    </div>
                  );
                })}
              </CwdContext.Provider>
            </AgentImageContext.Provider>
          </FileScopeProvider>
          {children}
        </div>
      </div>
      <ScrollThumb scroller={ref} />
      <TurnMap scroller={ref} entries={mapEntries} onJump={jumpTo} />
    </div>
  );
}
