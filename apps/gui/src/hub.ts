// Live updates from `GET /v1/events`. Events trigger a debounced re-fetch of the resource
// they concern (and session views fold their agent's events, see session.ts); REST
// responses stay the source of truth. Unknown event types are ignored.

import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { Agent } from "@bindings/Agent";
import type { Event as HubEvent } from "@bindings/Event";
import type { HubInfo } from "@bindings/HubInfo";
import type { ListQuestionsResponse } from "@bindings/ListQuestionsResponse";
import type { NetworkOverview } from "@bindings/NetworkOverview";
import type { PluginInfo } from "@bindings/PluginInfo";
import type { Work } from "@bindings/Work";
import { api, errorText, getBridge, refuseRequests } from "./api";
import { ResourceCache } from "./lib/resourceCache";
import { HubCacheRegistry, type HubCacheEntryOptions } from "./lib/hubCache";
import { catalogEvent } from "./lib/catalogEvents";
import { clearRefusals, forgetHub, noteHub } from "./lib/features";
import { notifyHostScopeChange } from "./lib/hostScope";
import { HostSnapshotPark, hostCacheIdentity } from "./lib/hosts";

export type { HubEvent };

/** The hub API this GUI speaks: `API_VERSION` in crates/api-types. */
export const API_VERSION = "v2";

/** "connecting", "connected" or "offline: <reason>". */
export type ConnectionStatus = string;

/** The hub speaks another API version: nothing is asked of it or taken from it. */
export type VersionMismatch = { hub: string; gui: string };

const eventListeners = new Set<(event: HubEvent) => void>();
const statusListeners = new Set<() => void>();
let status: ConnectionStatus = "connecting";
let mismatch: VersionMismatch | undefined;
let started = false;
/** What the event stream says, before the hub's version is checked. */
let transport: ConnectionStatus = "connecting";
/** Numbers each check, so one for a stream that has since dropped is ignored. */
let checks = 0;
let connectionEpoch = 0;
let latestSeq = 0;

/** Records the highest known event sequence number from snapshots or SSE so early reconnects use `since=`. */
export function noteKnownSeq(seq: number): void {
  if (Number.isFinite(seq) && seq > latestSeq) {
    latestSeq = seq;
  }
}

function setStatus(next: ConnectionStatus) {
  status = next;
  statusListeners.forEach((l) => l());
}

/**
 * The event stream's own status. "connected" becomes ours only once the hub's API version
 * matches; a hub that speaks another one is refused, never half-used.
 */
function setTransport(next: ConnectionStatus) {
  clearTimeout(pluginRefresh);
  pluginRefresh = undefined;
  // Transient reconnect on the same hub keeps stale lists rendered and forces revalidation once up.
  if (next !== "connected") {
    connectionEpoch++;
    pluginCatalog.invalidate();
    hubCache.invalidateAll();
  }
  transport = next;
  const mine = ++checks;
  if (next !== "connected") return setStatus(next);
  setStatus("connecting");
  const check = () =>
    api.info().then(
      (info) => {
        if (mine !== checks) return;
        if (info.api === API_VERSION) {
          mismatch = undefined;
          refuseRequests(undefined);
          hubCache.seed(HUB_INFO_KEY, info, loadHubInfo, { pinned: true });
          setStatus("connected");
          prewarmCoreResources(info);
          return;
        }
        mismatch = { hub: info.api, gui: API_VERSION };
        const reason = `hub API ${info.api}, GUI API ${API_VERSION}: update both to the same version`;
        refuseRequests(reason);
        connectionEpoch++;
        pluginCatalog.reset();
        hubCache.resetAll();
        setStatus(`offline: ${reason}`);
      },
      (err) => {
        if (mine !== checks) return;
        // The stream is up but the hub did not answer: try again while it stays up.
        setStatus(`offline: ${errorText(err)}`);
        setTimeout(() => mine === checks && transport === "connected" && void check(), 2000);
      },
    );
  void check();
}

function dispatch(data: string) {
  if (mismatch) return;
  let event: HubEvent;
  try {
    event = JSON.parse(data);
  } catch {
    return;
  }
  if (!event || typeof event !== "object" || typeof event.type !== "string") return;
  if (typeof event.seq === "number") noteKnownSeq(event.seq);
  if (event.type === "device.updated") clearRefusals();
  eventListeners.forEach((l) => l(event));
}

const hostPark = new HostSnapshotPark();

function parkCurrentHost(hostId: string) {
  const resources = new Map<string, unknown>();
  const keys = new Set([HUB_INFO_KEY, AGENTS_KEY, WORKS_KEY, QUESTIONS_KEY, QUOTA_KEY, NETWORK_KEY, ...fallbackPredicates.keys()]);
  for (const key of keys) {
    const data = hubCache.peek(key)?.snapshot().data;
    if (data !== undefined) resources.set(key, data);
  }
  hostPark.save(hostId, { resources, plugins: pluginCatalog.snapshot().data, seq: latestSeq });
}

function switchHostCache(nextHostId: string, validIds?: readonly string[]) {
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
  clearTimeout(pluginRefresh);
  pluginRefresh = undefined;
  connectionEpoch++;
  latestSeq = 0;
  mismatch = undefined;
  refuseRequests(undefined);
  clearRefusals();
  forgetHub();
  pluginCatalog.reset();
  hubCache.resetAll();

  if (nextHostId === "unpaired") {
    hostPark.clear();
    return;
  }

  const parked = hostPark.get(nextHostId);
  if (parked) {
    latestSeq = parked.seq;
    if (parked.plugins !== undefined) {
      pluginCatalog.seed(parked.plugins as PluginInfo[]);
      pluginCatalog.invalidate();
    }
    const coreLoaders: Record<string, () => Promise<unknown>> = {
      [HUB_INFO_KEY]: loadHubInfo, [AGENTS_KEY]: loadAgents,
      [WORKS_KEY]: loadWorks, [QUESTIONS_KEY]: loadQuestions, [NETWORK_KEY]: loadNetwork,
    };
    for (const [key, data] of parked.resources) {
      const existing = hubCache.peek(key);
      if (existing) { existing.seed(data); existing.invalidate(); }
      else if (coreLoaders[key]) { hubCache.seed(key, data, coreLoaders[key], { pinned: true }); hubCache.invalidate(key); }
      if (key === HUB_INFO_KEY && (data as HubInfo)?.features) noteHub((data as HubInfo).features);
    }
  }
  setTransport(transport);
}

/** Opens the event stream once per page load. */
export function startEvents() {
  if (started) return;
  started = true;
  // A CLI installed or removed in a terminal has no hub event. Re-read on return
  // to the window; this does not force CLI version or quota probes.
  window.addEventListener("focus", schedulePlugins);
  document.addEventListener("visibilitychange", () => { if (document.visibilityState === "visible") schedulePlugins(); });
  const bridge = getBridge();
  if (bridge) {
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
    if (bridge.connection) {
      let connUpdates = 0;
      bridge.connection.onState((next) => {
        connUpdates++;
        onHostIdentity(hostCacheIdentity(next), next.hosts?.map((h) => h.id));
      });
      const before = connUpdates;
      void bridge.connection.get().then(
        (next) => { if (before === connUpdates) onHostIdentity(hostCacheIdentity(next), next.hosts?.map((h) => h.id)); },
        () => {},
      );
    }
    if (bridge.remoteClient) {
      let snapUpdates = 0;
      bridge.remoteClient.onSnapshot((snap) => {
        snapUpdates++;
        onHostIdentity(hostCacheIdentity(undefined, snap), snap.hosts?.map((h) => h.id));
      });
      const snap = bridge.remoteClient.getSnapshot();
      if (snapUpdates === 0) onHostIdentity(hostCacheIdentity(undefined, snap), snap.hosts?.map((h) => h.id));
    }
    // Subscribe before starting the relay so no event is missed.
    bridge.onStatus(setTransport);
    bridge.onEvent(dispatch);
    bridge.startEvents();
  } else {
    void webEvents();
  }
}

/** Reads the SSE stream with `fetch` (EventSource drops named events it does not know). */
async function webEvents() {
  let last: string | undefined;
  onHubReset(() => {
    last = undefined;
  });
  for (;;) {
    setTransport("connecting");
    try {
      // Resume from the SSE cursor or the latest snapshot seq so early disconnects never lose events.
      const resumeFrom = last ?? (latestSeq > 0 ? String(latestSeq) : undefined);
      const url = resumeFrom ? `/v1/events?since=${encodeURIComponent(resumeFrom)}` : "/v1/events?live=true";
      const response = await fetch(url, {
        headers: resumeFrom ? { "last-event-id": resumeFrom, accept: "text/event-stream" } : { accept: "text/event-stream" },
      });
      if (!response.ok || !response.body) throw new Error(`hub answered ${response.status}`);
      setTransport("connected");
      const reader = response.body.pipeThrough(new TextDecoderStream()).getReader();
      let buf = "";
      for (;;) {
        const { value, done } = await reader.read();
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
          if (data.length) dispatch(data.join("\n"));
        }
      }
      setTransport("offline: event stream ended");
    } catch (err) {
      setTransport(`offline: ${errorText(err)}`);
    }
    await new Promise((r) => setTimeout(r, 2000));
  }
}

export function onHubEvent(listener: (event: HubEvent) => void): () => void {
  eventListeners.add(listener);
  return () => eventListeners.delete(listener);
}

const subscribeStatus = (l: () => void) => { statusListeners.add(l); return () => statusListeners.delete(l); };
const getConnectionStatus = () => status;
const getVersionMismatch = () => mismatch;
export const useConnectionStatus = (): ConnectionStatus => useSyncExternalStore(subscribeStatus, getConnectionStatus);
/** Set while the hub speaks another API version than this GUI. */
export const useVersionMismatch = (): VersionMismatch | undefined => useSyncExternalStore(subscribeStatus, getVersionMismatch);

export type Loaded<T> = { data?: T; error?: string; loading: boolean; reload: () => void };

export type SharedResourceOptions = HubCacheEntryOptions & { enabled?: boolean; canLoad?: () => boolean; debounceMs?: number };

export const HUB_INFO_KEY = "hubInfo";
export const AGENTS_KEY = "agents";
export const WORKS_KEY = "works";
export const QUESTIONS_KEY = "questions";
export const QUOTA_KEY = "quota";
export const NETWORK_KEY = "network";

const isHubInfoEvent = (e: HubEvent) => e.type === "node.changed" || e.type === "hub.started";
const isAgentEvent = (e: HubEvent) => e.type === "agent.created" || e.type === "agent.updated" || e.type === "agent.removed" || e.type === "agent.status_changed";
const isWorkEvent = (e: HubEvent) => e.type.startsWith("work.") || e.type.startsWith("run.");
const isQuestionEvent = (e: HubEvent) => e.type.startsWith("human.");
const isNetworkEvent = (e: HubEvent) => e.type === "network.changed" || e.type === "account.created" || e.type === "account.updated" || e.type === "account.removed";

const loadNetwork = (): Promise<NetworkOverview> => api.network();

const agentsLoadedListeners = new Set<(agents: readonly Agent[]) => void>();
export function onAgentsLoaded(listener: (agents: readonly Agent[]) => void): () => void {
  agentsLoadedListeners.add(listener);
  return () => agentsLoadedListeners.delete(listener);
}

const loadHubInfo = (): Promise<HubInfo> => api.info();
const loadAgents = (): Promise<Agent[]> =>
  api.listAgents(true).then((r) => {
    const agents = r.agents;
    agentsLoadedListeners.forEach((l) => {
      try {
        l(agents);
      } catch {
        // ignore listener errors
      }
    });
    return agents;
  });
const loadWorks = async (): Promise<Work[]> => {
  const { works } = await api.listWorks();
  return works.slice().sort((a, b) => b.updated_at.localeCompare(a.updated_at));
};
const loadQuestions = (): Promise<ListQuestionsResponse> => api.questions(true);

type ResourceSnapshot<T> = { data?: T; error?: string; loading: boolean };
const EMPTY_SNAPSHOT: ResourceSnapshot<never> = { loading: false };
const emptySnapshot = <T,>(): ResourceSnapshot<T> => EMPTY_SNAPSHOT;
const NOOP_SUBSCRIBE = () => () => {};
const NOOP_RELOAD = () => {};

type ActiveWatch = {
  relevant: (event: HubEvent) => boolean;
  canLoad: () => boolean;
  debounceMs?: number;
};

const hubCache = new HubCacheRegistry({ formatError: errorText });
const activeWatchers = new Map<string, Set<ActiveWatch>>();
const fallbackPredicates = new Map<string, (event: HubEvent) => boolean>();

export function onHubReset(listener: () => void): () => void {
  return hubCache.onReset(listener);
}

export type InstallJobProgress = {
  plugin: string;
  action: string;
  lines: string[];
  dropped: number;
  done?: { ok: boolean; reason?: string; code?: number };
};

const installJobListeners = new Set<() => void>();
let installJobsSnapshot: Record<string, InstallJobProgress> = {};
const installDismissTimers = new Map<string, ReturnType<typeof setTimeout>>();
function clearInstallDismissTimer(plugin: string): void {
  const timer = installDismissTimers.get(plugin);
  if (timer !== undefined) {
    clearTimeout(timer);
    installDismissTimers.delete(plugin);
  }
}
function emitInstallJobs() {
  installJobListeners.forEach((l) => l());
}
onHubReset(() => {
  latestSeq = 0;
  for (const timer of installDismissTimers.values()) clearTimeout(timer);
  installDismissTimers.clear();
  if (Object.keys(installJobsSnapshot).length === 0) return;
  installJobsSnapshot = {};
  emitInstallJobs();
});
onHubEvent((e) => {
  if (e.type === "cli.install.started") {
    const { plugin, action } = e.data;
    clearInstallDismissTimer(plugin);
    installJobsSnapshot = { ...installJobsSnapshot, [plugin]: { plugin, action, lines: [], dropped: 0 } };
    emitInstallJobs();
  } else if (e.type === "cli.install.output") {
    const { plugin, line, dropped } = e.data;
    const job = installJobsSnapshot[plugin];
    if (!job) return;
    // Only the tail is kept: an installer may print thousands of lines.
    installJobsSnapshot = { ...installJobsSnapshot, [plugin]: { ...job, lines: [...job.lines, line].slice(-200), dropped } };
    emitInstallJobs();
  } else if (e.type === "cli.install.finished") {
    const { plugin, ok, reason, code } = e.data;
    clearInstallDismissTimer(plugin);
    const job = installJobsSnapshot[plugin];
    if (!job) return;
    installJobsSnapshot = { ...installJobsSnapshot, [plugin]: { ...job, done: { ok, reason: reason ?? undefined, code: code ?? undefined } } };
    emitInstallJobs();
    if (ok) {
      installDismissTimers.set(plugin, setTimeout(() => { installDismissTimers.delete(plugin); dismissInstallJob(plugin); }, 5000));
    }
  }
});

const subscribeInstallJobs = (l: () => void) => {
  installJobListeners.add(l);
  return () => installJobListeners.delete(l);
};
const getInstallJobsSnapshot = () => installJobsSnapshot;

/** Persistent per-plugin CLI install/upgrade progress shared across vendor tab switches. */
export function useInstallJobs(): Record<string, InstallJobProgress> {
  return useSyncExternalStore(subscribeInstallJobs, getInstallJobsSnapshot);
}

export function recordInstallJobError(plugin: string, action: string, reason: string): void {
  clearInstallDismissTimer(plugin);
  installJobsSnapshot = {
    ...installJobsSnapshot,
    [plugin]: { plugin, action, lines: [], dropped: 0, done: { ok: false, reason } },
  };
  emitInstallJobs();
}

export async function refreshPluginCatalog(plugin?: string): Promise<void> {
  await api.refreshPlugins(plugin);
  await pluginCatalog.refresh();
}

export function dismissInstallJob(plugin: string): void {
  clearInstallDismissTimer(plugin);
  if (!(plugin in installJobsSnapshot)) return;
  const next = { ...installJobsSnapshot };
  delete next[plugin];
  installJobsSnapshot = next;
  emitInstallJobs();
}

export function peekHubResource<T>(key: string): T | undefined {
  return hubCache.peek<T>(key)?.snapshot().data;
}

export function patchHubResource<T>(key: string, updater: (current: T | undefined) => T | undefined): void {
  hubCache.peek<T>(key)?.patch(updater);
}

export function upsertAgentInCache(agent: Agent): void {
  patchHubResource<Agent[]>(AGENTS_KEY, (list) => {
    if (!list) return undefined;
    const idx = list.findIndex((a) => a.id === agent.id);
    if (idx < 0) return [agent, ...list];
    const next = list.slice();
    next[idx] = agent;
    return next;
  });
}

export function patchWorkInCache(work: Work): void {
  patchHubResource<Work[]>(WORKS_KEY, (list) => {
    if (!list) return undefined;
    const idx = list.findIndex((w) => w.id === work.id);
    const next = idx < 0 ? [work, ...list] : list.map((w, i) => (i === idx ? work : w));
    return next.sort((a, b) => b.updated_at.localeCompare(a.updated_at));
  });
}

onHubEvent((event) => {
  // Fold agent and work SSE payloads directly into shared caches for 0ms sidebar/panel updates.
  switch (event.type) {
    case "agent.created":
    case "agent.updated":
      upsertAgentInCache(event.data.agent);
      break;
    case "agent.status_changed":
      patchHubResource<Agent[]>(AGENTS_KEY, (list) => {
        if (!list) return undefined;
        const idx = list.findIndex((a) => a.id === event.data.id);
        if (idx < 0 || list[idx].status === event.data.to) return undefined;
        const next = list.slice();
        next[idx] = { ...next[idx], status: event.data.to, updated_at: event.ts };
        return next;
      });
      break;
    case "agent.removed":
      patchHubResource<Agent[]>(AGENTS_KEY, (list) => {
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
  for (const key of fallbackPredicates.keys()) {
    const entry = hubCache.peek(key);
    if (!entry) continue;
    const watchers = activeWatchers.get(key);
    if (watchers && watchers.size > 0) {
      let matched = false;
      let canRefresh = false;
      let debounceMs: number | undefined;
      for (const watch of watchers) {
        if (!watch.relevant(event)) continue;
        matched = true;
        if (watch.canLoad()) {
          canRefresh = true;
          if (watch.debounceMs !== undefined) {
            debounceMs = debounceMs === undefined ? watch.debounceMs : Math.min(debounceMs, watch.debounceMs);
          }
        }
      }
      if (!matched) continue;
      if (canRefresh && entry.subscriberCount > 0 && status === "connected") {
        hubCache.scheduleRefresh(key, debounceMs);
      } else {
        hubCache.invalidate(key);
      }
    } else if (fallbackPredicates.get(key)?.(event)) {
      hubCache.invalidate(key);
    }
  }
});

const pluginCatalog = new ResourceCache(() => api.listPlugins().then((r) => r.plugins), 30_000, errorText);
let pluginRefresh: ReturnType<typeof setTimeout> | undefined;
function schedulePlugins() {
  if (status !== "connected") return;
  // Coalesce a burst without starving refreshes under a continuous quota event stream.
  if (pluginRefresh !== undefined) return;
  pluginRefresh = setTimeout(() => {
    pluginRefresh = undefined;
    if (status === "connected") void pluginCatalog.refresh();
  }, 250);
}
onHubEvent((event) => {
  const change = catalogEvent(event.type);
  if (change) {
    if (change === "reset") pluginCatalog.reset();
    schedulePlugins();
  }
});
// First usable connection has no event burst to debounce. Start immediately; mounts
// join this read, and reconnect/identity resets have already discarded the old list.
statusListeners.add(() => { if (status === "connected") pluginCatalog.ensure(); });
const refreshPlugins = () => status === "connected" ? pluginCatalog.refresh() : Promise.resolve();

/** Warms essential shared lists right after handshake so navigation between tabs renders immediately. */
function prewarmCoreResources(info: HubInfo) {
  fallbackPredicates.set(HUB_INFO_KEY, isHubInfoEvent);
  pluginCatalog.ensure();
  prefetchHubResource(AGENTS_KEY, loadAgents, isAgentEvent, { pinned: true });
  prefetchHubResource(QUESTIONS_KEY, loadQuestions, isQuestionEvent, { pinned: true });
  if (info.features?.includes("work")) {
    prefetchHubResource(WORKS_KEY, loadWorks, isWorkEvent, { pinned: true });
  }
}

export function refreshHubResource(key: string): Promise<void> {
  if (status !== "connected") return Promise.resolve();
  return hubCache.refresh(key);
}

export function prefetchHubResource<T>(
  key: string,
  load: () => Promise<T>,
  relevant: (event: HubEvent) => boolean,
  options?: { maxAgeMs?: number; pinned?: boolean; canLoad?: () => boolean; debounceMs?: number },
): void {
  fallbackPredicates.set(key, relevant);
  if (status !== "connected" || options?.canLoad?.() === false) return;
  hubCache.ensure(key, load, { maxAgeMs: options?.maxAgeMs, pinned: options?.pinned });
}

/**
 * Reads a keyed resource from the shared SWR hub cache, keeping stale data visible across remounts
 * and brief reconnects while revalidating in the background and on matching hub events.
 */
export function useSharedHubResource<T>(
  key: string | null | undefined,
  load: () => Promise<T>,
  relevant: (event: HubEvent) => boolean,
  options?: SharedResourceOptions,
): Loaded<T> {
  const enabled = options?.enabled !== false && Boolean(key);
  const relevantRef = useRef(relevant);
  relevantRef.current = relevant;
  const canLoadRef = useRef(options?.canLoad);
  canLoadRef.current = options?.canLoad;

  const cache = enabled && key
    ? hubCache.getOrCreate<T>(key, load, {
        maxAgeMs: options?.maxAgeMs,
        pinned: options?.pinned,
      })
    : undefined;

  const state = useSyncExternalStore<ResourceSnapshot<T>>(
    cache ? cache.subscribe : NOOP_SUBSCRIBE,
    cache ? cache.snapshot : emptySnapshot,
  );

  useEffect(() => {
    if (!enabled || !key || !cache) return;
    fallbackPredicates.set(key, (e) => relevantRef.current(e));
    const watch: ActiveWatch = {
      relevant: (e) => relevantRef.current(e),
      canLoad: () => canLoadRef.current?.() !== false,
      debounceMs: options?.debounceMs,
    };
    let set = activeWatchers.get(key);
    if (!set) {
      set = new Set();
      activeWatchers.set(key, set);
    }
    set.add(watch);
    const tryEnsure = () => {
      if (status === "connected" && canLoadRef.current?.() !== false) {
        cache.ensure();
      }
    };
    tryEnsure();
    let prev = status;
    const onStatus = () => {
      if (status === "connected" && prev !== "connected") tryEnsure();
      prev = status;
    };
    statusListeners.add(onStatus);
    return () => {
      statusListeners.delete(onStatus);
      set.delete(watch);
      if (set.size === 0) activeWatchers.delete(key);
    };
  }, [enabled, key, cache, options?.debounceMs]);

  const reload = useCallback(() => {
    if (!enabled || !key || status !== "connected" || canLoadRef.current?.() === false) return;
    void hubCache.refresh(key);
  }, [enabled, key]);

  if (!enabled) {
    return { data: undefined, error: undefined, loading: false, reload: NOOP_RELOAD };
  }
  return { ...state, reload };
}

/** A shared model list for every picker; no empty flash when Home is mounted again. */
export function usePlugins() {
  const state = useSyncExternalStore(pluginCatalog.subscribe, pluginCatalog.snapshot);
  useEffect(() => { if (status === "connected") pluginCatalog.ensure(); }, []);
  return { ...state, reload: refreshPlugins };
}

/** Shared hub metadata that reloads automatically when the hub name changes or reconnects. */
export const useHubInfo = (_deps: unknown[] = [], canLoad?: () => boolean) =>
  useSharedHubResource<HubInfo>(HUB_INFO_KEY, loadHubInfo, isHubInfoEvent, { canLoad, pinned: true });
/** Shared work groups list, enabled only when the hub supports `work`. */
export const useWorks = (enabled = true) =>
  useSharedHubResource<Work[]>(WORKS_KEY, loadWorks, isWorkEvent, { enabled, pinned: true });
/** Canonical shared hooks used across multiple views. */
export const useSharedAgents = () => useSharedHubResource<Agent[]>(AGENTS_KEY, loadAgents, isAgentEvent, { pinned: true });
export const useSharedQuestions = () => useSharedHubResource<ListQuestionsResponse>(QUESTIONS_KEY, loadQuestions, isQuestionEvent, { pinned: true });
export const useSharedNetwork = () => useSharedHubResource<NetworkOverview>(NETWORK_KEY, loadNetwork, isNetworkEvent, { pinned: true });
export function seedNetworkOverview(data: NetworkOverview): void {
  fallbackPredicates.set(NETWORK_KEY, isNetworkEvent);
  hubCache.seed(NETWORK_KEY, data, loadNetwork, { pinned: true });
}

/**
 * Loads a view-local resource, then re-loads it (debounced) whenever `relevant` accepts an event
 * and whenever the event stream (re)connects. Preserves rendered data across brief reconnects.
 */
export function useHubData<T>(
  load: () => Promise<T>,
  deps: unknown[],
  relevant: (event: HubEvent) => boolean,
  canLoad?: () => boolean,
): Loaded<T> {
  const [state, setState] = useState<{ data?: T; error?: string; loading: boolean }>({ loading: true });
  const relevantRef = useRef(relevant);
  relevantRef.current = relevant;
  const canLoadRef = useRef(canLoad);
  canLoadRef.current = canLoad;
  // Requests are numbered; a response is applied unless a newer one already was. (Dropping
  // every response but the latest starves the view while events keep arriving.)
  const generation = useRef(0);
  const applied = useRef(0);

  const reload = useCallback(() => {
    if (status !== "connected" || canLoadRef.current?.() === false) return;
    const mine = ++generation.current;
    const epoch = connectionEpoch;
    const fresh = () => status === "connected" && epoch === connectionEpoch && mine > applied.current && ((applied.current = mine), true);
    load().then(
      (data) => fresh() && setState({ data, loading: false }),
      (err) => fresh() && setState((s) => ({ data: s.data, error: errorText(err), loading: false })),
    );
  }, deps);

  useEffect(() => {
    // Responses to requests made for the previous `deps` no longer apply.
    applied.current = generation.current;
    // Keep stale data rendered while revalidating on the same hub; only onHubReset blanks.
    setState((s) => (s.data !== undefined ? { data: s.data, loading: true } : { loading: true }));
    reload();
    let timer: ReturnType<typeof setTimeout> | undefined;
    let deadline: number | undefined;
    const clearPending = () => {
      clearTimeout(timer);
      timer = undefined;
      deadline = undefined;
    };
    const schedule = () => {
      if (timer !== undefined) { clearTimeout(timer); timer = undefined; }
      const now = Date.now();
      if (deadline === undefined) deadline = now + 400;
      const remaining = deadline - now;
      if (remaining <= 0) { deadline = undefined; reload(); return; }
      timer = setTimeout(() => { clearPending(); reload(); }, Math.min(250, remaining));
    };
    const offEvent = onHubEvent((e) => relevantRef.current(e) && schedule());
    const offReset = onHubReset(() => { clearPending(); applied.current = generation.current; setState({ loading: true }); });
    let prev = status;
    const onStatus = () => {
      if (status !== "connected") {
        clearPending();
        applied.current = generation.current;
        // Keep rendered data across transient mobile disconnects; onHubReset wipes on hub switch.
        setState((s) => (s.data !== undefined ? s : { loading: true }));
      }
      if (status === "connected" && prev !== "connected") schedule();
      prev = status;
    };
    statusListeners.add(onStatus);
    return () => {
      clearTimeout(timer);
      offEvent();
      offReset();
      statusListeners.delete(onStatus);
    };
  }, [reload]);

  return { ...state, reload };
}
