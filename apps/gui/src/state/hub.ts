// Live updates from `GET /v1/events`, host cache switching, and canonical domain resource hooks.

import { useEffect, useSyncExternalStore } from "react";
import type { Agent } from "@bindings/Agent";
import type { HubInfo } from "@bindings/HubInfo";
import type { ListQuestionsResponse } from "@bindings/ListQuestionsResponse";
import type { NetworkOverview } from "@bindings/NetworkOverview";
import type { PluginInfo } from "@bindings/PluginInfo";
import type { Work } from "@bindings/Work";
import type { WorkDetail } from "@bindings/WorkDetail";
import { api, errorText, refuseRequests } from "../api.ts";
import { startHubBridgeEvents } from "../platform/bridge.ts";
import {
  HUB_KEYS,
  hubStore,
  onHubReset,
  patchHubResource,
  prefetchHubResource,
  useSharedHubResource,
} from "./hubCacheStore.ts";
import { API_VERSION, conversationActivityAgent, hubEventBus, noteKnownSeq, onHubEvent, type ConnectionStatus, type HubEvent } from "../hubEvents.ts";
import { clearRefusals, forgetHub, noteHub } from "../lib/features.ts";
import { notifyHostScopeChange } from "../lib/hostScope.ts";
import { HostSnapshotPark, hostCacheIdentity } from "../lib/hosts.ts";
import { compareInstants } from "../lib/listTime.ts";

export { useHubData } from "./hubCacheStore.ts";

let started = false;
/** What the event stream says, before the hub's version is checked. */
let transport: ConnectionStatus = "connecting";
/** Numbers each check, so one for a stream that has since dropped is ignored. */
let checks = 0;
let retryTimer: ReturnType<typeof setTimeout> | undefined;

function clearRetryTimer() {
  if (retryTimer !== undefined) {
    clearTimeout(retryTimer);
    retryTimer = undefined;
  }
}

const isHubInfoEvent = (e: HubEvent) => e.type === "hub.changed" || e.type === "hub.started";
const isAgentEvent = (e: HubEvent) =>
  e.type === "agent.created" || e.type === "agent.updated" || e.type === "agent.removed"
  || e.type === "agent.status_changed" || e.type === "agent.session_started"
  || e.type === "work.created" || e.type === "work.updated"
  || e.type === "run.status_changed" || e.type === "task.status_changed" || e.type === "task.handed_off";
const isWorkEvent = (e: HubEvent) => e.type.startsWith("work.") || e.type.startsWith("run.");
const isQuestionEvent = (e: HubEvent) => e.type.startsWith("human.");
const isNetworkEvent = (e: HubEvent) => e.type === "network.changed" || e.type === "account.created" || e.type === "account.updated" || e.type === "account.removed";

const loadHubInfo = (): Promise<HubInfo> => api.info();
const loadNetwork = (): Promise<NetworkOverview> => api.network();
const loadWorks = async (): Promise<Work[]> => {
  const { works } = await api.listWorks();
  return works.slice().sort((a, b) => b.updated_at.localeCompare(a.updated_at));
};
const loadQuestions = (): Promise<ListQuestionsResponse> => api.questions(true);

type ListedAgent = Awaited<ReturnType<typeof api.listAgents>>["agents"][number];
// Hold the newest SSE clock even before the first roster arrives (or when a new agent is
// still absent from an in-flight roster). Reset with the hub identity, not a transient reconnect.
const activityClocks = new Map<string, string>();
onHubReset(() => activityClocks.clear());

function newerActivity(current: string | null, incoming: string | null | undefined): string | null {
  return incoming && (!current || compareInstants(incoming, current) > 0) ? incoming : current;
}

function mergeAgentActivity(current: ListedAgent[] | undefined, incoming: ListedAgent[]): ListedAgent[] {
  const cached = new Map<string, string | null>(current?.map((agent) => [agent.id, agent.last_activity_at]));
  return incoming.map((agent) => {
    const last_activity_at = newerActivity(newerActivity(agent.last_activity_at, cached.get(agent.id)), activityClocks.get(agent.id));
    return last_activity_at === agent.last_activity_at ? agent : { ...agent, last_activity_at };
  });
}

const agentsLoadedListeners = new Set<(agents: readonly ListedAgent[], seq: number) => void>();
export function onAgentsLoaded(listener: (agents: readonly ListedAgent[], seq: number) => void): () => void {
  agentsLoadedListeners.add(listener);
  return () => agentsLoadedListeners.delete(listener);
}

const loadAgents = (): Promise<ListedAgent[]> => {
  const seq = hubEventBus.getLatestSeq();
  const epoch = hubEventBus.getEpoch();
  hubStore.cache.peek<ListedAgent[]>(HUB_KEYS.agents)?.setRefreshMerge(mergeAgentActivity);
  return api.listAgents(true).then((r) => {
    const agents = r.agents;
    if (hubEventBus.getEpoch() === epoch) agentsLoadedListeners.forEach((l) => {
      try {
        l(agents, seq);
      } catch {
        // ignore listener errors
      }
    });
    return agents;
  });
};

/** Warms essential shared lists right after handshake so navigation between tabs renders immediately. */
function prewarmCoreResources(info: HubInfo) {
  hubStore.fallbackPredicates.set(HUB_KEYS.info, isHubInfoEvent);
  hubStore.plugins.ensure();
  prefetchHubResource(HUB_KEYS.agents, loadAgents, isAgentEvent, { pinned: true });
  prefetchHubResource(HUB_KEYS.questions, loadQuestions, isQuestionEvent, { pinned: true });
  if (info.features?.includes("work")) {
    prefetchHubResource(HUB_KEYS.works, loadWorks, isWorkEvent, { pinned: true });
  }
}

/**
 * The event stream's own status. "connected" becomes ours only once the hub's API version
 * matches; a hub that speaks another one is refused, never half-used.
 */
function setTransport(next: ConnectionStatus) {
  clearRetryTimer();
  hubStore.clearPluginRefresh();
  // Transient reconnect on the same hub keeps stale lists rendered and forces revalidation once up.
  if (next !== "connected") {
    hubEventBus.bumpEpoch();
    hubStore.plugins.invalidate();
    hubStore.cache.invalidateAll();
  }
  transport = next;
  const mine = ++checks;
  if (next !== "connected") return hubEventBus.setStatus(next);
  hubEventBus.setStatus("connecting");
  const check = () => {
    const checkHostId = hostPark.currentHostId;
    return api.info().then(
      (info) => {
        if (mine !== checks || hostPark.currentHostId !== checkHostId) return;
        if (info.api === API_VERSION) {
          hubEventBus.setMismatch(undefined);
          refuseRequests(undefined);
          hubStore.cache.seed(HUB_KEYS.info, info, loadHubInfo, { pinned: true });
          hubEventBus.setStatus("connected");
          prewarmCoreResources(info);
          return;
        }
        hubEventBus.setMismatch({ hub: info.api, gui: API_VERSION });
        const reason = `hub API ${info.api}, GUI API ${API_VERSION}: update both to the same version`;
        refuseRequests(reason);
        hubEventBus.bumpEpoch();
        hubStore.plugins.reset();
        hubStore.cache.resetAll();
        hubEventBus.setStatus(`offline: ${reason}`);
      },
      (err) => {
        if (mine !== checks || hostPark.currentHostId !== checkHostId) return;
        // The stream is up but the hub did not answer: try again while it stays up.
        hubEventBus.setStatus(`offline: ${errorText(err)}`);
        clearRetryTimer();
        retryTimer = setTimeout(() => {
          retryTimer = undefined;
          if (mine === checks && transport === "connected" && hostPark.currentHostId === checkHostId) void check();
        }, 2000);
      },
    );
  };
  void check();
}

const hostPark = new HostSnapshotPark();

function parkCurrentHost(hostId: string) {
  const resources = new Map<string, unknown>();
  const keys = new Set<string>([
    HUB_KEYS.info,
    HUB_KEYS.agents,
    HUB_KEYS.works,
    HUB_KEYS.questions,
    HUB_KEYS.quota,
    HUB_KEYS.network,
    ...hubStore.fallbackPredicates.keys(),
  ]);
  for (const key of keys) {
    const data = hubStore.cache.peek(key)?.snapshot().data;
    if (data !== undefined) resources.set(key, data);
  }
  hostPark.save(hostId, { resources, plugins: hubStore.plugins.snapshot().data, seq: hubEventBus.getLatestSeq() });
}

function switchHostCache(nextHostId: string, validIds?: readonly string[]) {
  clearRetryTimer();
  const prevHostId = hostPark.currentHostId;
  hostPark.currentHostId = nextHostId;
  const canParkPrev =
    prevHostId !== undefined &&
    prevHostId !== nextHostId &&
    prevHostId !== "unpaired" &&
    (validIds === undefined || validIds.includes(prevHostId));
  if (canParkPrev) {
    parkCurrentHost(prevHostId);
  } else if (prevHostId !== undefined && prevHostId !== nextHostId) {
    hostPark.delete(prevHostId);
  }
  hostPark.prune(validIds);
  const parked = nextHostId !== "unpaired" ? hostPark.get(nextHostId) : undefined;
  hubStore.clearPluginRefresh();
  hubEventBus.bumpEpoch();
  hubEventBus.setMismatch(undefined);
  refuseRequests(undefined);
  clearRefusals();
  forgetHub();
  hubStore.plugins.reset();
  hubStore.cache.resetAll();
  if (parked) {
    hubEventBus.setLatestSeq(parked.seq);
  } else {
    hubEventBus.resetSeq();
  }

  if (nextHostId === "unpaired") {
    hostPark.clear();
    return;
  }

  if (parked) {
    if (parked.plugins !== undefined) {
      hubStore.plugins.seed(parked.plugins as PluginInfo[]);
      hubStore.plugins.invalidate();
    }
    const coreLoaders: Record<string, () => Promise<unknown>> = {
      [HUB_KEYS.info]: loadHubInfo,
      [HUB_KEYS.agents]: loadAgents,
      [HUB_KEYS.works]: loadWorks,
      [HUB_KEYS.questions]: loadQuestions,
      [HUB_KEYS.network]: loadNetwork,
    };
    for (const [key, data] of parked.resources) {
      const existing = hubStore.cache.peek(key);
      if (existing) {
        existing.seed(data);
        existing.invalidate();
      } else if (coreLoaders[key]) {
        hubStore.cache.seed(key, data, coreLoaders[key], { pinned: true });
        hubStore.cache.invalidate(key);
      }
      if (key === HUB_KEYS.info && (data as HubInfo)?.features) noteHub((data as HubInfo).features);
    }
  }
}

/** Opens the event stream once per page load. */
export function startEvents() {
  if (started) return;
  started = true;
  // A CLI installed or removed in a terminal has no hub event. Re-read on return
  // to the window; this does not force CLI version or quota probes.
  window.addEventListener("focus", hubStore.schedulePlugins);
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "visible") hubStore.schedulePlugins();
  });
  const onHostIdentity = (nextId: string, validIds?: readonly string[]) => {
    const prevId = hostPark.currentHostId;
    notifyHostScopeChange(nextId, validIds);
    if (prevId === undefined) {
      hostPark.currentHostId = nextId;
      hostPark.prune(validIds);
      if (nextId === "unpaired") switchHostCache("unpaired", validIds);
      return;
    }
    if (prevId !== nextId) {
      switchHostCache(nextId, validIds);
    } else {
      hostPark.prune(validIds);
    }
  };
  const startedBridge = startHubBridgeEvents({
    onSnapshot: (snap) => onHostIdentity(hostCacheIdentity(undefined, snap), snap.hosts?.map((h) => h.id)),
    onConnection: (next) => onHostIdentity(hostCacheIdentity(next), next.hosts?.map((h) => h.id)),
    onStatus: setTransport,
    onEvent: hubEventBus.dispatch,
  });
  if (!startedBridge) {
    webEvents();
  }
}

/** Reads the SSE stream with `fetch` (EventSource drops named events it does not know). */
function webEvents() {
  let last: string | undefined;
  let documentLifetime: AbortController | undefined;
  onHubReset(() => {
    last = undefined;
  });

  const run = async (signal: AbortSignal) => {
    while (!signal.aborted) {
      setTransport("connecting");
      const connection = new AbortController();
      const abortConnection = () => connection.abort();
      signal.addEventListener("abort", abortConnection, { once: true });
      try {
        // Resume strictly from the SSE stream's own cursor (`last`), never from HTTP snapshot
        // responses, so reading another agent's snapshot can never skip events on this stream.
        const resumeFrom = last;
        const url = resumeFrom ? `/v1/events?since=${encodeURIComponent(resumeFrom)}` : "/v1/events?live=true";
        const response = await fetch(url, {
          headers: resumeFrom ? { "last-event-id": resumeFrom, accept: "text/event-stream" } : { accept: "text/event-stream" },
          signal: connection.signal,
        });
        if (signal.aborted) return;
        if (!response.ok || !response.body) throw new Error(`hub answered ${response.status}`);
        setTransport("connected");
        const reader = response.body.pipeThrough(new TextDecoderStream()).getReader();
        let buf = "";
        for (;;) {
          const { value, done } = await reader.read();
          if (signal.aborted) return;
          if (done) break;
          buf += value.replace(/\r/g, "");
          let end;
          while ((end = buf.indexOf("\n\n")) >= 0) {
            const block = buf.slice(0, end);
            buf = buf.slice(end + 2);
            const data: string[] = [];
            for (const line of block.split("\n")) {
              const i = line.indexOf(":");
              const field = i < 0 ? line : line.slice(0, i);
              const value = i < 0 ? "" : line.slice(i + 1).replace(/^ /, "");
              if (field === "id") {
                last = value;
                const seq = Number(value);
                if (Number.isFinite(seq)) noteKnownSeq(seq);
              } else if (field === "data") data.push(value);
            }
            if (data.length) hubEventBus.dispatch(data.join("\n"));
          }
        }
        setTransport("offline: event stream ended");
      } catch (err) {
        if (signal.aborted) return;
        setTransport(`offline: ${errorText(err)}`);
      } finally {
        signal.removeEventListener("abort", abortConnection);
        // A reader or event handler can fail while the HTTP response is still open.
        // Close that response before allowing the retry loop to create another one.
        connection.abort();
      }
      await new Promise((r) => setTimeout(r, 2000));
    }
  };

  const start = () => {
    if (documentLifetime) return;
    documentLifetime = new AbortController();
    void run(documentLifetime.signal);
  };
  window.addEventListener("pagehide", () => {
    documentLifetime?.abort();
    documentLifetime = undefined;
    clearRetryTimer();
    checks++;
  });
  // A document restored from the back/forward cache resumes from its own last event.
  window.addEventListener("pageshow", start);
  start();
}

export function upsertAgentInCache(agent: Agent): void {
  patchHubResource<ListedAgent[]>(HUB_KEYS.agents, (list) => {
    if (!list) return undefined;
    const idx = list.findIndex((a) => a.id === agent.id);
    if (idx < 0) return undefined;
    const next = list.slice();
    next[idx] = { ...next[idx], ...agent };
    return next;
  });
}

export function patchWorkInCache(work: Work): void {
  patchHubResource<WorkDetail>(`workDetail:${work.id}`, (detail) => {
    if (!detail || detail.work.updated_at > work.updated_at) return undefined;
    return { ...detail, work };
  });
  patchHubResource<Work[]>(HUB_KEYS.works, (list) => {
    if (!list) return undefined;
    const idx = list.findIndex((w) => w.id === work.id);
    if (idx >= 0 && list[idx].updated_at > work.updated_at) return undefined;
    const next = idx < 0 ? [work, ...list] : list.map((w, i) => (i === idx ? work : w));
    return next.sort((a, b) => b.updated_at.localeCompare(a.updated_at));
  });
}

onHubEvent((event) => {
  const activeAgent = conversationActivityAgent(event);
  if (activeAgent) {
    const previous = activityClocks.get(activeAgent);
    if (!previous || compareInstants(event.ts, previous) > 0) {
      activityClocks.set(activeAgent, event.ts);
      patchHubResource<ListedAgent[]>(HUB_KEYS.agents, (list) => {
        if (!list) return undefined;
        const idx = list.findIndex((agent) => agent.id === activeAgent);
        if (idx < 0) return undefined;
        const agent = list[idx];
        const last_activity_at = newerActivity(agent.last_activity_at, event.ts);
        if (last_activity_at === agent.last_activity_at) return undefined;
        const next = list.slice();
        next[idx] = { ...agent, last_activity_at };
        return next;
      });
    }
    // Streaming output and tool deltas already carry the authoritative persisted time.
    // They need no full roster HTTP request; normal metadata changes retain their debounce.
    return;
  }
  // Fold agent and work SSE payloads directly into shared caches for 0ms sidebar/panel updates.
  switch (event.type) {
    case "agent.created":
    case "agent.updated":
      upsertAgentInCache(event.data.agent);
      break;
    case "agent.status_changed":
      patchHubResource<Agent[]>(HUB_KEYS.agents, (list) => {
        if (!list) return undefined;
        const idx = list.findIndex((a) => a.id === event.data.id);
        if (idx < 0 || list[idx].status === event.data.to) return undefined;
        const next = list.slice();
        next[idx] = { ...next[idx], status: event.data.to, updated_at: event.ts };
        return next;
      });
      break;
    case "agent.removed":
      activityClocks.delete(event.data.id);
      patchHubResource<Agent[]>(HUB_KEYS.agents, (list) => {
        if (!list) return undefined;
        const next = list.filter((a) => a.id !== event.data.id);
        return next.length === list.length ? undefined : next;
      });
      break;
    case "work.created":
    case "work.updated":
      patchWorkInCache(event.data.work);
      break;
  }
});

/** A shared model list for every picker; no empty flash when Home is mounted again. */
export function usePlugins() {
  const state = useSyncExternalStore(hubStore.plugins.subscribe, hubStore.plugins.snapshot);
  useEffect(() => {
    if (hubEventBus.getStatus() === "connected") hubStore.plugins.ensure();
  }, []);
  return { ...state, reload: hubStore.refreshPlugins };
}

/** Shared hub metadata that reloads automatically when the hub name changes or reconnects. */
export const useHubInfo = (_deps: unknown[] = [], canLoad?: () => boolean) =>
  useSharedHubResource<HubInfo>(HUB_KEYS.info, loadHubInfo, isHubInfoEvent, { canLoad, pinned: true });
/** Shared work groups list, enabled only when the hub supports `work`. */
export const useWorks = (enabled = true) =>
  useSharedHubResource<Work[]>(HUB_KEYS.works, loadWorks, isWorkEvent, { enabled, pinned: true });
/** Canonical shared hooks used across multiple views. */
export const useSharedAgents = () => useSharedHubResource<ListedAgent[]>(HUB_KEYS.agents, loadAgents, isAgentEvent, { pinned: true });
export const useSharedQuestions = () => useSharedHubResource<ListQuestionsResponse>(HUB_KEYS.questions, loadQuestions, isQuestionEvent, { pinned: true });
export const useSharedNetwork = () => useSharedHubResource<NetworkOverview>(HUB_KEYS.network, loadNetwork, isNetworkEvent, { pinned: true });
export function seedNetworkOverview(data: NetworkOverview): void {
  hubStore.fallbackPredicates.set(HUB_KEYS.network, isNetworkEvent);
  hubStore.cache.seed(HUB_KEYS.network, data, loadNetwork, { pinned: true });
}
