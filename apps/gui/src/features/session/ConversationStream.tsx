import { useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import type { Agent } from "@bindings/Agent";
import type { Handoff } from "@bindings/Handoff";
import type { RunDetail } from "@bindings/RunDetail";
import type { TimelineEntry } from "@bindings/TimelineEntry";
import { inConversation } from "../../lib/conversation";
import type { SegmentMark } from "../../lib/segments";
import { entryAt, entryKey } from "../../lib/transcriptFold";
import type { WorkDecision } from "../../lib/workNotes";
import { AgentImageContext, FileScopeProvider, useFileScope } from "../../ui/Prose";
import { ScrollThumb } from "../../shell/scrollthumb";
import { ConversationItem, conversationItemKey, mergeStreamNotes } from "./ConversationItem";
import { groupTimelineNotices } from "./TimelineNoticeModel";
import { ConversationEmpty, type RoundMark } from "./ConversationNotes";
import { TurnMap, type MapEntry } from "./TurnMap";
import { HISTORY_PAGE, byTime, sessionScroll } from "./model";
import { ScrollAnchor, type ScrollGeometry } from "./scrollAnchor";
import { CwdContext } from "./sessionContext";
import msgStyles from "./SessionMessage.module.css";
import sl from "./StreamLayout.module.css";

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
  members,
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
  members?: Set<string>;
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
  const anchor = useRef(new ScrollAnchor(initialSaved?.stick ?? true));
  const pendingRestore = useRef<SavedScroll | null>(initialSaved && !initialSaved.stick ? initialSaved : null);
  const restoreFetching = useRef(false);
  const [restoreFetched, setRestoreFetched] = useState(false);
  const activeAgentRef = useRef(agent.id);
  const navigating = useRef(false);
  const saveScrollRaf = useRef<number | null>(null);
  const entries = useMemo(
    () => rawEntries.filter((entry) => entry.kind !== "turn" || inConversation(entry)),
    [rawEntries],
  );
  const [firstId, setFirstId] = useState<string>();
  const pendingScroll = useRef<{ id: string; offset?: number }>(null);
  const remembered = firstId ? entries.findIndex((entry) => entryKey(entry) === firstId) : -1;
  const defaultFirst = Math.max(0, entries.length - HISTORY_PAGE);
  const restoredAnchorId = pendingRestore.current?.anchorId;
  const restoreIndex = restoredAnchorId ? entries.findIndex((entry) => entryKey(entry) === restoredAnchorId) : -1;
  const first = remembered >= 0 ? remembered : restoreIndex >= 0
    ? Math.min(defaultFirst, Math.max(0, restoreIndex - 10)) : defaultFirst;
  const visible = first ? entries.slice(first) : entries;
  const outerScope = useFileScope();
  const fileScope = useMemo(() => outerScope ?? { kind: "agent" as const, agent: agent.id }, [outerScope, agent.id]);
  const turns = useMemo(() => entries.filter((e) => e.kind === "turn"), [entries]);
  const asked = turns.filter((turn) => !turn.from);
  const mapKey = asked.map((t) => t.message_id).join(",");
  const mapEntries = useMemo<MapEntry[]>(() => asked.map((t) => ({ id: t.message_id, text: t.input })), [mapKey]);
  const notes = useMemo(
    () => mergeStreamNotes(entries, handoffs, works, rounds, segments),
    [entries, handoffs, works, rounds, segments],
  );

  function geometry(el: HTMLDivElement): ScrollGeometry {
    return { top: el.scrollTop, height: el.scrollHeight, client: el.clientHeight, width: el.clientWidth };
  }

  function updateFollowStyle(el: HTMLDivElement) {
    el.toggleAttribute("data-following", anchor.current.following);
  }

  function retainPage() {
    if (!firstId && entries[first]) setFirstId(entryKey(entries[first]));
  }

  function browse() {
    anchor.current.browse();
    retainPage();
    if (ref.current) updateFollowStyle(ref.current);
  }

  function syncLayout(el: HTMLDivElement, before = geometry(el)) {
    if (pendingScroll.current || pendingRestore.current) return;
    const top = anchor.current.layout(before);
    if (top === undefined) return;
    updateFollowStyle(el);
    if (top !== null && Math.abs(before.top - top) >= 1) el.scrollTop = top;
    anchor.current.record({ ...before, top: el.scrollTop });
  }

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
    const target = findEntry(el, id);
    if (!target) return;
    browse();
    pendingScroll.current = { id, offset: target.getBoundingClientRect().top - el.getBoundingClientRect().top };
    setFirstId(entryKey(entries[Math.max(0, first - HISTORY_PAGE)]));
  }

  function fetchOlder() {
    const firstVisible = entries[0];
    if (!firstVisible || !fetchEarlier) return;
    const reqAgentId = agent.id;
    const id = entryKey(firstVisible);
    fetchingRef.current = true;
    setFetching("loading");
    browse();
    fetchEarlier().then(
      (older) => {
        if (activeAgentRef.current !== reqAgentId) return;
        fetchingRef.current = false;
        setFetching("idle");
        const shown = older.find((e) => e.kind !== "turn" || inConversation(e));
        const el = ref.current;
        const target = el && findEntry(el, id);
        if (!shown || !el || !target) return;
        if (anchor.current.following) return;
        pendingScroll.current = { id, offset: target.getBoundingClientRect().top - el.getBoundingClientRect().top };
        setFirstId(entryKey(shown));
      },
      () => {
        if (activeAgentRef.current !== reqAgentId) return;
        fetchingRef.current = false;
        setFetching("failed");
      },
    );
  }

  function jumpTo(id: string, behavior: "auto" | "smooth" = "smooth") {
    const el = ref.current;
    if (!el) return;
    pendingRestore.current = null;
    navigating.current = false;
    browse();
    const target = findEntry(el, id);
    if (target) {
      navigating.current = behavior === "smooth";
      target.scrollIntoView({ block: "start", behavior });
      anchor.current.record(geometry(el));
      target.classList.remove(sl.turnFlash);
      void target.offsetWidth;
      target.classList.add(sl.turnFlash);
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
    jumpTo(focusMessageId, "auto");
  }, [focusMessageId, entries]);

  const segmentDone = useRef<string | undefined>(undefined);
  useEffect(() => {
    const mark = focusSegment ? segments?.find((m) => m.id === focusSegment) : undefined;
    if (!mark || segmentDone.current === focusSegment) return;
    const el = ref.current?.querySelector<HTMLElement>(`[data-segment="${CSS.escape(mark.id)}"]`);
    if (el) {
      segmentDone.current = focusSegment;
      pendingRestore.current = null;
      navigating.current = false;
      browse();
      el.scrollIntoView({ block: "start" });
      if (ref.current) anchor.current.record(geometry(ref.current));
      el.classList.remove(sl.turnFlash);
      void el.offsetWidth;
      el.classList.add(sl.turnFlash);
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

  // Persist scroll position per conversation when switching A -> B -> A, and reset transient refs on agent switch.
  useLayoutEffect(() => {
    const el = ref.current;
    if (activeAgentRef.current !== agent.id) {
      if (saveScrollRaf.current !== null && typeof cancelAnimationFrame === "function") {
        cancelAnimationFrame(saveScrollRaf.current);
        saveScrollRaf.current = null;
      }
      if (el && !pendingRestore.current && el.scrollHeight > el.clientHeight) {
        sessionScroll.save(activeAgentRef.current, captureScroll(el, anchor.current.following));
      }
      activeAgentRef.current = agent.id;
      pendingScroll.current = null;
      navigating.current = false;
      restoreFetching.current = false;
      setRestoreFetched(false);
      fetchingRef.current = false;
      setFetching("idle");
      setFirstId(undefined);
      jumpedRef.current = undefined;
      askedAllFor.current = undefined;
      segmentDone.current = undefined;
      const saved = !focusMessageId && !focusSegment ? sessionScroll.load(agent.id) : undefined;
      anchor.current = new ScrollAnchor(saved?.stick ?? true);
      pendingRestore.current = saved && !saved.stick ? saved : null;
    }
    return () => {
      if (saveScrollRaf.current !== null && typeof cancelAnimationFrame === "function") {
        cancelAnimationFrame(saveScrollRaf.current);
        saveScrollRaf.current = null;
      }
      const node = ref.current;
      if (node && !pendingRestore.current && node.scrollHeight > node.clientHeight) {
        sessionScroll.save(agent.id, captureScroll(node, anchor.current.following));
      }
    };
  }, [agent.id, focusMessageId, focusSegment]);

  // ResizeObserver runs after layout and before paint. Observe the actual scrollport as well
  // as the transcript: keyboard, composer, attachments, wrapping and output all use this owner.
  useLayoutEffect(() => {
    const el = ref.current;
    const inner = innerRef.current;
    if (!el || !inner) return;
    updateFollowStyle(el);
    syncLayout(el);
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => syncLayout(el));
    observer.observe(el);
    observer.observe(inner);
    return () => observer.disconnect();
  }, [agent.id]);

  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const pending = pendingScroll.current;
    if (pending) {
      pendingScroll.current = null;
      pendingRestore.current = null;
      navigating.current = false;
      const target = findEntry(el, pending.id);
      if (!target) {
        anchor.current.record(geometry(el));
        return;
      }
      browse();
      if (pending.offset === undefined) {
        target.scrollIntoView({ block: "start" });
        target.classList.remove(sl.turnFlash);
        void target.offsetWidth;
        target.classList.add(sl.turnFlash);
      } else {
        el.scrollTop += target.getBoundingClientRect().top - el.getBoundingClientRect().top - pending.offset;
      }
      anchor.current.record(geometry(el));
      return;
    }
    const restore = pendingRestore.current;
    if (restore && visible.length > 0) {
      const target = restore.anchorId ? findEntry(el, restore.anchorId) : null;
      if (!target && restore.anchorId && hasMore && fetchEarlier && !restoreFetched) {
        // A saved anchor may belong to a page that was fetched before switching sessions.
        if (!restoreFetching.current) {
          restoreFetching.current = true;
          const requestedAgent = agent.id;
          const done = () => {
            if (activeAgentRef.current === requestedAgent && ref.current) setRestoreFetched(true);
          };
          void fetchEarlier(true).then(done, done);
        }
        return;
      }
      const nextTop = sessionScroll.resolveTop(
        restore,
        target
          ? {
              currentTop: target.getBoundingClientRect().top,
              containerTop: el.getBoundingClientRect().top,
              currentScrollTop: el.scrollTop,
            }
          : undefined,
      );
      browse();
      el.scrollTop = nextTop;
      anchor.current.record(geometry(el));
      pendingRestore.current = null;
    }
  }, [visible, first, restoreFetched, focusMessageId, focusSegment]);

  // Never pile pre-page annotations above `visible[0]` when server pagination (`hasMore`) is active.
  const floorAt = (first > 0 || hasMore) && visible[0] ? entryAt(visible[0]) : undefined;
  const shownNotes = floorAt ? notes.filter((note) => note.at >= floorAt) : notes;

  // An interrupted map animation becomes an ordinary user scroll. The thumb is a sibling
  // of the scrollport, so capture the navigation-cancelling gesture at their shared wrapper.
  const cancelNavigation = () => { navigating.current = false; };
  return (
    <div className={sl.convoWrap} data-convo-wrap="" onPointerDownCapture={cancelNavigation}
      onWheelCapture={cancelNavigation} onKeyDownCapture={cancelNavigation}>
      <div
        className={`convo ${sl.convo}`}
        role="log"
        aria-busy={fetching === "loading"}
        ref={ref}
        onScrollEnd={cancelNavigation}
        onScroll={(e) => {
          if (pendingScroll.current || pendingRestore.current) return;
          const el = e.currentTarget;
          const next = geometry(el);
          const wasFollowing = anchor.current.following;
          if (navigating.current) {
            anchor.current.record(next);
          } else if (anchor.current.scroll(next)) {
            updateFollowStyle(el);
            if (!anchor.current.following && el.scrollTop < 24) loadEarlier();
            if (!wasFollowing && anchor.current.following) setFirstId(undefined);
          } else {
            syncLayout(el, next);
          }
          if (!anchor.current.following) retainPage();
          const targetAgentId = agent.id;
          if (typeof requestAnimationFrame !== "function") {
            sessionScroll.save(targetAgentId, captureScroll(el, anchor.current.following));
            return;
          }
          if (saveScrollRaf.current !== null) return;
          saveScrollRaf.current = requestAnimationFrame(() => {
            saveScrollRaf.current = null;
            const node = ref.current;
            if (!node || pendingRestore.current || activeAgentRef.current !== targetAgentId) return;
            sessionScroll.save(targetAgentId, captureScroll(node, anchor.current.following));
          });
        }}
      >
        <div className={sl.convoInner} ref={innerRef}>
          {top}
          {(first > 0 || hasMore) && (
            <button
              type="button"
              className={`ghost small ${msgStyles.conversationEarlier}`}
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
          {turns.length === 0 && !top && <ConversationEmpty agent={agent} members={members} />}
          <FileScopeProvider value={fileScope}>
            <AgentImageContext.Provider value={agent.id}>
              <CwdContext.Provider value={agent.cwd}>
                {groupTimelineNotices(byTime(visible, shownNotes)).map(({ item, attempts }) => (
                  <ConversationItem
                    key={conversationItemKey(item)}
                    item={item}
                    attempts={attempts}
                    agent={agent}
                    agents={agents}
                    tree={tree}
                    rounds={rounds}
                    onSendNow={onSendNow}
                    onWithdraw={onWithdraw}
                  />
                ))}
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
