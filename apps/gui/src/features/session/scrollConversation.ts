import { useEffect, useEffectEvent, useLayoutEffect, useRef, useState, type KeyboardEvent, type PointerEvent as ReactPointerEvent, type TouchEvent, type UIEvent } from "react";
import type { TimelineEntry } from "@bindings/TimelineEntry";
import type { SegmentMark } from "../../lib/segments";
import { entryAt, entryKey } from "../../lib/transcriptFold";
import { HISTORY_PAGE } from "./model";
import { sessionScroll } from "./scrollMemory";
import { ScrollAnchor, type ScrollGeometry, type ScrollInput } from "./scrollAnchor";
import sl from "./StreamLayout.module.css";

type SavedScroll = NonNullable<ReturnType<typeof sessionScroll.load>>;

const findEntry = (element: HTMLElement, id: string) =>
  element.querySelector<HTMLElement>(`[data-entry="${CSS.escape(id)}"]`);

function captureScroll(el: HTMLDivElement, stick: boolean): SavedScroll {
  if (stick) return { scrollTop: el.scrollTop, stick: true };
  const containerTop = el.getBoundingClientRect().top;
  const nodes = el.querySelectorAll<HTMLElement>("[data-entry]");
  for (const node of nodes) {
    const rect = node.getBoundingClientRect();
    if (rect.height > 0 && rect.bottom > containerTop) {
      const anchorId = node.dataset.entry;
      if (anchorId) {
        return { scrollTop: el.scrollTop, stick: false, anchorId, anchorOffset: rect.top - containerTop };
      }
    }
  }
  return { scrollTop: el.scrollTop, stick: false };
}

/** Owns scroll intent, history paging and navigation on the conversation's single scrollport. */
export function useConversationScroll({
  agentId,
  rawEntries,
  hasMore,
  fetchEarlier,
  focusMessageId,
  focusSegment,
  segments,
}: {
  agentId: string;
  rawEntries: TimelineEntry[];
  hasMore: boolean;
  fetchEarlier?: (all?: boolean) => Promise<TimelineEntry[]>;
  focusMessageId?: string;
  focusSegment?: string;
  segments?: SegmentMark[];
}) {
  const ref = useRef<HTMLDivElement>(null);
  const innerRef = useRef<HTMLDivElement>(null);
  const initialSaved = !focusMessageId && !focusSegment ? sessionScroll.load(agentId) : undefined;
  const anchor = useRef(new ScrollAnchor(initialSaved?.stick ?? true));
  const pendingRestore = useRef<SavedScroll | null>(initialSaved && !initialSaved.stick ? initialSaved : null);
  const restoreFetching = useRef(false);
  const [restoreFetched, setRestoreFetched] = useState(false);
  const activeAgentRef = useRef(agentId);
  const scrollbarPointer = useRef<{ id: number; y: number } | null>(null);
  const touchPoint = useRef<{ x: number; y: number } | null>(null);
  const saveScrollRaf = useRef<number | null>(null);
  const entries = rawEntries;
  const [firstId, setFirstId] = useState<string>();
  const pendingScroll = useRef<{ id: string; offset?: number }>(null);
  const remembered = firstId ? entries.findIndex((entry) => entryKey(entry) === firstId) : -1;
  const defaultFirst = Math.max(0, entries.length - HISTORY_PAGE);
  const restoredAnchorId = pendingRestore.current?.anchorId;
  const restoreIndex = restoredAnchorId ? entries.findIndex((entry) => entryKey(entry) === restoredAnchorId) : -1;
  const first = remembered >= 0 ? remembered : restoreIndex >= 0
    ? Math.min(defaultFirst, Math.max(0, restoreIndex - 10)) : defaultFirst;
  const visible = first ? entries.slice(first) : entries;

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
    if (top !== null && Math.abs(before.top - top) >= 1) {
      el.scrollTop = top;
      anchor.current.record(geometry(el));
    } else {
      anchor.current.record(before);
    }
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
    const reqAgentId = agentId;
    const id = entryKey(firstVisible);
    fetchingRef.current = true;
    setFetching("loading");
    browse();
    fetchEarlier().then(
      (older) => {
        if (activeAgentRef.current !== reqAgentId) return;
        fetchingRef.current = false;
        setFetching("idle");
        const shown = older[0];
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

  const [requestedJump, setRequestedJump] = useState<string>();
  function jumpTo(id: string, behavior: "auto" | "smooth" = "smooth") {
    const el = ref.current;
    if (!el) return;
    pendingRestore.current = null;
    browse();
    const target = findEntry(el, id);
    if (target) {
      target.scrollIntoView({ block: "start", behavior });
      anchor.current.record(geometry(el));
      target.classList.remove(sl.turnFlash);
      void target.offsetWidth;
      target.classList.add(sl.turnFlash);
      return;
    }
    const index = entries.findIndex((entry) => entryKey(entry) === id);
    if (index < 0) {
      if (hasMore && fetchEarlier) {
        setRequestedJump(id);
        void fetchEarlier(true).catch(() => setRequestedJump(undefined));
      }
      return;
    }
    pendingScroll.current = { id };
    setFirstId(entryKey(entries[Math.max(0, index - 10)]));
  }

  useEffect(() => {
    if (!requestedJump) return;
    if (entries.some((entry) => entryKey(entry) === requestedJump)) {
      jumpTo(requestedJump, "auto");
      setRequestedJump(undefined);
    } else if (!hasMore) {
      setRequestedJump(undefined);
    }
  }, [requestedJump, entries, hasMore]);

  const jumpedRef = useRef<string | undefined>(undefined);
  const askedAllFor = useRef<string | undefined>(undefined);
  useEffect(() => {
    if (!focusMessageId || jumpedRef.current === focusMessageId) return;
    const entry = entries.find((e) => e.kind === "turn" && e.message_id === focusMessageId)
      ?? entries.find((e) => (e.kind === "receipt" || e.kind === "input_refused" || e.kind === "unattached_steer") && e.message_id === focusMessageId);
    if (!entry) {
      if (hasMore && fetchEarlier && askedAllFor.current !== focusMessageId) {
        askedAllFor.current = focusMessageId;
        void fetchEarlier(true).catch(() => {});
      }
      return;
    }
    jumpedRef.current = focusMessageId;
    jumpTo(entryKey(entry), "auto");
  }, [focusMessageId, entries]);

  const segmentDone = useRef<string | undefined>(undefined);
  useEffect(() => {
    const mark = focusSegment ? segments?.find((m) => m.id === focusSegment) : undefined;
    if (!mark || segmentDone.current === focusSegment) return;
    const el = ref.current?.querySelector<HTMLElement>(`[data-segment="${CSS.escape(mark.id)}"]`);
    if (el) {
      segmentDone.current = focusSegment;
      pendingRestore.current = null;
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
    if (activeAgentRef.current !== agentId) {
      if (saveScrollRaf.current !== null && typeof cancelAnimationFrame === "function") {
        cancelAnimationFrame(saveScrollRaf.current);
        saveScrollRaf.current = null;
      }
      if (el && !pendingRestore.current && el.scrollHeight > el.clientHeight) {
        sessionScroll.save(activeAgentRef.current, captureScroll(el, anchor.current.following));
      }
      activeAgentRef.current = agentId;
      pendingScroll.current = null;
      scrollbarPointer.current = null;
      touchPoint.current = null;
      restoreFetching.current = false;
      setRestoreFetched(false);
      fetchingRef.current = false;
      setFetching("idle");
      setFirstId(undefined);
      setRequestedJump(undefined);
      jumpedRef.current = undefined;
      askedAllFor.current = undefined;
      segmentDone.current = undefined;
      const saved = !focusMessageId && !focusSegment ? sessionScroll.load(agentId) : undefined;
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
        sessionScroll.save(agentId, captureScroll(node, anchor.current.following));
      }
    };
  }, [agentId, focusMessageId, focusSegment]);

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
  }, [agentId]);

  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const pending = pendingScroll.current;
    if (pending) {
      pendingScroll.current = null;
      pendingRestore.current = null;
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
          const requestedAgent = agentId;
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

  function commitIntent(el: HTMLDivElement, wasFollowing: boolean) {
    updateFollowStyle(el);
    if (!anchor.current.following) retainPage();
    if (!wasFollowing && anchor.current.following) setFirstId(undefined);
  }

  function beginInput(direction: ScrollInput) {
    const el = ref.current;
    if (!el || pendingScroll.current || pendingRestore.current) return;
    const wasFollowing = anchor.current.following;
    anchor.current.input(direction, geometry(el));
    commitIntent(el, wasFollowing);
  }

  function verticalInput(target: EventTarget | null, delta: number) {
    const el = ref.current;
    if (!el || !delta || !(target instanceof Element) || !el.contains(target)) return;
    // Nested overflow areas own scroll gestures they can consume.
    for (let node: Element | null = target; node && node !== el; node = node.parentElement) {
      const style = getComputedStyle(node);
      if (!/^(auto|scroll|overlay)$/.test(style.overflowY)) continue;
      const range = node.scrollHeight - node.clientHeight;
      if (range > 0 && (delta < 0 ? node.scrollTop > 0 : node.scrollTop < range)) return;
      if (range > 0 && style.overscrollBehaviorY !== "auto") return;
    }
    beginInput(delta < 0 ? "up" : "down");
  }

  const onWheel = useEffectEvent((e: WheelEvent) => {
    if (!e.defaultPrevented && !e.ctrlKey && !e.shiftKey && Math.abs(e.deltaY) > Math.abs(e.deltaX)) {
      verticalInput(e.target, e.deltaY);
    }
  });

  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    // React delegates wheel events through a passive listener. The compositor can scroll
    // before that listener records the input, losing the movement that resumes following.
    // Listen on the scrollport before the native default action, without canceling it.
    const wheel = (event: WheelEvent) => onWheel(event);
    el.addEventListener("wheel", wheel, { passive: false });
    return () => el.removeEventListener("wheel", wheel);
  }, [agentId]);

  function onTouchStart(e: TouchEvent<HTMLDivElement>) {
    const touch = e.touches.length === 1 ? e.touches[0] : undefined;
    touchPoint.current = touch ? { x: touch.clientX, y: touch.clientY } : null;
    anchor.current.endInput();
  }

  function onTouchMove(e: TouchEvent<HTMLDivElement>) {
    const previous = touchPoint.current;
    if (!previous || e.touches.length !== 1) return;
    const { clientX: x, clientY: y } = e.touches[0];
    touchPoint.current = { x, y };
    if (!e.defaultPrevented && Math.abs(y - previous.y) > Math.abs(x - previous.x)) {
      verticalInput(e.target, previous.y - y);
    }
  }

  function onTouchEnd() {
    touchPoint.current = null;
    // Keep the direction through native momentum, which ends at scrollend.
  }

  function onKeyDown(e: KeyboardEvent<HTMLDivElement>) {
    if (e.defaultPrevented || e.altKey || e.metaKey || !(e.target instanceof Element)) return;
    if (e.target.closest("input, textarea, select, [contenteditable]:not([contenteditable='false'])")) return;
    if (e.key === " " && e.target.closest("button, a[href], summary, [role='button']")) return;
    if (e.ctrlKey && e.key !== "Home" && e.key !== "End") return;
    if (["ArrowUp", "PageUp", "Home"].includes(e.key) || (e.key === " " && e.shiftKey)) {
      verticalInput(e.target, -1);
    } else if (["ArrowDown", "PageDown", "End", " "].includes(e.key)) {
      verticalInput(e.target, 1);
    }
  }

  // The custom thumb is a sibling of the scrollport. Capture its pointer before it writes
  // scrollTop and keep the input active for the duration of the drag outside the wrapper.
  function onPointerDown(e: ReactPointerEvent<HTMLDivElement>) {
    const el = ref.current;
    if (!el || e.button !== 0 || e.pointerType === "touch" || !(e.target instanceof Element)) return;
    anchor.current.endInput();
    if (e.target === el || (!el.contains(e.target) && !e.target.closest("[data-turn-map]"))) {
      scrollbarPointer.current = { id: e.pointerId, y: e.clientY };
      beginInput("scrollbar");
    }
  }

  const moveScrollbar = useEffectEvent((e: PointerEvent) => {
    const pointer = scrollbarPointer.current;
    if (!pointer || pointer.id !== e.pointerId || pointer.y === e.clientY) return;
    beginInput(e.clientY < pointer.y ? "up" : "down");
    pointer.y = e.clientY;
  });
  const releaseScrollbar = useEffectEvent((e: PointerEvent) => {
    if (scrollbarPointer.current?.id !== e.pointerId) return;
    scrollbarPointer.current = null;
    // The last thumb write may precede its asynchronous scroll event.
    if (ref.current) observeScroll(ref.current);
    anchor.current.endInput();
  });

  useEffect(() => {
    const move = (e: PointerEvent) => moveScrollbar(e);
    const release = (e: PointerEvent) => releaseScrollbar(e);
    window.addEventListener("pointermove", move, true);
    window.addEventListener("pointerup", release);
    window.addEventListener("pointercancel", release);
    return () => {
      window.removeEventListener("pointermove", move, true);
      window.removeEventListener("pointerup", release);
      window.removeEventListener("pointercancel", release);
    };
  }, []);

  function onScrollEnd() {
    if (scrollbarPointer.current !== null || touchPoint.current !== null) return;
    if (ref.current) observeScroll(ref.current);
    anchor.current.endInput();
  }

  function observeScroll(el: HTMLDivElement) {
    if (pendingScroll.current || pendingRestore.current) return;
    const next = geometry(el);
    const wasFollowing = anchor.current.following;
    if (anchor.current.scroll(next)) {
      commitIntent(el, wasFollowing);
      if (!anchor.current.following && el.scrollTop < 24) loadEarlier();
      if (anchor.current.following) syncLayout(el, next);
    } else {
      syncLayout(el, next);
    }
    if (!anchor.current.following) retainPage();
    const targetAgentId = agentId;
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
  }

  function onScroll(e: UIEvent<HTMLDivElement>) {
    observeScroll(e.currentTarget);
  }

  return { ref, innerRef, entries, first, visible, fetching, loadEarlier, jumpTo,
    onScroll, onScrollEnd, onPointerDown, onTouchStart, onTouchMove, onTouchEnd, onKeyDown };
}
