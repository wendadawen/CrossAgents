import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import type { RunDetail } from "@bindings/RunDetail";
import type { SessionSearchHit } from "@bindings/SessionSearchHit";
import type { Work } from "@bindings/Work";
import { api } from "../../api";
import { onConvSearch } from "../../lib/convSearch";
import { usePinned } from "../../lib/pins";
import { workRouteContext } from "../../lib/workGroup";
import { sessionHref } from "../../lib/text";
import { useUnread } from "../../state/activity";
import { deliverySnapshot } from "../../state/activityDelivery";
import { subscribeActivity } from "../../state/activitySubscription";
import { toConversationListView, type ConversationListInput } from "./model";

/** How long the list waits after the last key before asking the hub to search the content. */
const CONTENT_SEARCH_DELAY_MS = 300;

export function useConversationSearch(opts: {
  route: readonly string[];
  agents: ConversationListInput["agents"];
  works: Work[];
  runs: RunDetail[];
  waits: ConversationListInput["waits"];
  order: ReadonlySet<string>;
  gOrder: ReadonlySet<string>;
  now: number;
}) {
  const { route, agents, works, runs, waits, order, gOrder, now } = opts;
  const pinned = usePinned();
  const unread = useUnread();
  const deliveries = useSyncExternalStore(subscribeActivity, deliverySnapshot);
  const [query, setQuery] = useState("");
  const searchRef = useRef<HTMLInputElement>(null);

  // ⌘K / Ctrl+K and the menu bar focus the search.
  useEffect(
    () =>
      onConvSearch(() =>
        requestAnimationFrame(() => {
          searchRef.current?.focus();
          searchRef.current?.select();
        }),
      ),
    [],
  );

  const q = query.trim();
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
  const contentPending = [...q].length >= 2 && content?.query !== q;

  const busyAgentIds = useMemo(() => {
    const set = new Set<string>();
    for (const a of agents) {
      const delivery = deliveries.get(a.id);
      if (delivery && (delivery.state === "turn" || delivery.state === "starting")) set.add(a.id);
    }
    return set;
  }, [agents, deliveries]);
  const failedAgentIds = useMemo(() => new Set(Object.keys(unread).filter((id) => unread[id]?.kind === "error")), [unread]);

  const currentRoute = useMemo(() => {
    const target = workRouteContext(route, agents);
    if (target.workId) return `#/work/${encodeURIComponent(target.workId)}`;
    return target.agentId ? sessionHref(target.agentId) : "";
  }, [route, agents]);

  const view = useMemo(
    () =>
      toConversationListView({
        agents,
        works,
        runs,
        waits,
        busyAgentIds,
        failedAgentIds,
        pinned,
        order: { rows: [...order], groups: [...gOrder] },
        query,
        currentRoute,
        contentHits: content?.query === q ? content.hits : undefined,
        now,
      }),
    [agents, works, runs, waits, busyAgentIds, failedAgentIds, pinned, order, gOrder, query, currentRoute, content, q, now],
  );

  return { query, setQuery, q, searchRef, contentPending, currentRoute, view };
}
