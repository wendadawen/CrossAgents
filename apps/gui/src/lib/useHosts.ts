import { useEffect, useMemo } from "react";
import { useHubInfo } from "../hub";
import { registerHostScoped } from "./hostScope";
import { deriveMultiHostView, hostIdOfConnection, type MultiHostView } from "./hosts";
import { isMac } from "./shortcuts";
import { useConnectionState } from "./useConnection";
import { useRemoteSnapshot } from "./useRemoteSnapshot";

const ROUTE_MEMORY_KEY = "crossagents.hostRoutes.v1";
const routeMemory = new Map<string, string>();
let routeMemoryLoaded = false;
let lastLocalName: string | undefined;
let lastLocalOs: string | undefined;
let latestActiveHostId: string | undefined;
let programmaticSwitchTo: string | undefined;

function hydrateRouteMemory() {
  if (routeMemoryLoaded) return;
  routeMemoryLoaded = true;
  if (typeof sessionStorage === "undefined") return;
  try {
    const raw = sessionStorage.getItem(ROUTE_MEMORY_KEY);
    if (!raw) return;
    const parsed = JSON.parse(raw) as Record<string, unknown>;
    if (!parsed || typeof parsed !== "object") return;
    for (const [hostId, hash] of Object.entries(parsed)) {
      if (typeof hash === "string") routeMemory.set(hostId, normalizeRouteHash(hash));
    }
  } catch {
    // ignore storage errors
  }
}

function persistRouteMemory() {
  if (typeof sessionStorage === "undefined") return;
  try {
    sessionStorage.setItem(ROUTE_MEMORY_KEY, JSON.stringify(Object.fromEntries(routeMemory)));
  } catch {
    // ignore storage errors
  }
}

function normalizeRouteHash(hash?: string): string {
  const trimmed = (hash ?? "").trim();
  if (!trimmed || trimmed === "#") return "#/";
  return trimmed.startsWith("#") ? trimmed : trimmed.startsWith("/") ? `#${trimmed}` : `#/${trimmed}`;
}

export function saveHostRoute(hostId: string, hash: string): void {
  if (!hostId) return;
  hydrateRouteMemory();
  routeMemory.set(hostId, normalizeRouteHash(hash));
  persistRouteMemory();
}

export function getSavedHostRoute(hostId: string): string | undefined {
  if (!hostId) return undefined;
  hydrateRouteMemory();
  return routeMemory.get(hostId);
}

function clearHostRoute(hostId: string): void {
  if (!hostId) return;
  hydrateRouteMemory();
  if (routeMemory.delete(hostId)) persistRouteMemory();
}

registerHostScoped({
  onRemoved: clearHostRoute,
});

/** Returns `true` when the given hash targets a host-scoped agent/work/run resource. */
export function isHostScopedRoute(hash: string): boolean {
  const clean = normalizeRouteHash(hash);
  return /^#\/(?:s|work|runs)(?:\/|$)/.test(clean);
}

/** Returns any in-flight programmatic host switch target so `hashchange` attributes routes accurately. */
export function pendingHostSwitchTarget(): string | undefined {
  return programmaticSwitchTo;
}

/** Consumes any pending programmatic navigation marker for `hostId` (used by `App.tsx`). */
export function consumeProgrammaticHostSwitch(hostId: string): boolean {
  if (programmaticSwitchTo !== hostId) return false;
  programmaticSwitchTo = undefined;
  return true;
}

/** Maps `⌘1..9` (macOS) or `Ctrl+1..9` (non-macOS) to a 0-based host index. */
export function hostIndexFromShortcut(e: KeyboardEvent): number | null {
  if (e.altKey || e.shiftKey) return null;
  const mod = isMac ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey;
  if (!mod || !/^[1-9]$/.test(e.key)) return null;
  return Number(e.key) - 1;
}

function getConnectionBridge() {
  return typeof window !== "undefined" ? window.crossagents?.connection : undefined;
}

async function switchHostBridge(hostId: string): Promise<void> {
  const conn = getConnectionBridge();
  if (conn?.switchHost) {
    await conn.switchHost(hostId);
    return;
  }
  if (conn?.use) {
    await conn.use(hostId === "local" ? "local" : "remote");
  }
}

export async function renameHost(hostId: string, alias: string): Promise<void> {
  const conn = getConnectionBridge();
  if (conn?.renameHost) {
    await conn.renameHost(hostId, alias);
  }
}

export async function reconnectHost(hostId: string): Promise<void> {
  const conn = getConnectionBridge();
  if (conn?.reconnectHost) {
    await conn.reconnectHost(hostId);
    return;
  }
  if (conn?.reconnect) {
    await conn.reconnect();
  }
}

export async function forgetHost(hostId: string): Promise<void> {
  clearHostRoute(hostId);
  const conn = getConnectionBridge();
  if (conn?.forgetHost) {
    await conn.forgetHost(hostId);
    return;
  }
  if (conn?.forget) {
    await conn.forget();
  }
}

/**
 * Saves the outgoing host's current hash route, switches the active host through the bridge,
 * and navigates to `targetHash ?? savedRouteFor(hostId) ?? "#/"`.
 */
export async function switchHostWithRoute(hostId: string, targetHash?: string): Promise<void> {
  const conn = getConnectionBridge();
  const oldHostId =
    latestActiveHostId ??
    (conn ? hostIdOfConnection(await conn.get().catch(() => undefined)) : undefined);
  const currentHash = typeof window !== "undefined" ? window.location.hash : "#/";

  if (oldHostId && oldHostId === hostId) {
    if (targetHash !== undefined && typeof window !== "undefined") {
      const dest = normalizeRouteHash(targetHash);
      if (normalizeRouteHash(window.location.hash) !== dest) {
        window.location.hash = dest.slice(1);
      }
    }
    return;
  }

  if (oldHostId) saveHostRoute(oldHostId, currentHash);
  programmaticSwitchTo = hostId;
  try {
    await switchHostBridge(hostId);
  } catch (err) {
    if (programmaticSwitchTo === hostId) programmaticSwitchTo = undefined;
    throw err;
  }
  latestActiveHostId = hostId;

  if (typeof window !== "undefined") {
    const dest = targetHash !== undefined ? normalizeRouteHash(targetHash) : (getSavedHostRoute(hostId) ?? "#/");
    saveHostRoute(hostId, dest);
    if (normalizeRouteHash(window.location.hash) !== dest) {
      window.location.replace(dest);
    }
  }
}

async function dismissRevokedNoticeBridge(): Promise<void> {
  const conn = getConnectionBridge();
  if (conn?.dismissRevokedNotice) {
    await conn.dismissRevokedNotice();
  }
}

export type HostsHandle = MultiHostView & {
  revokedNotice?: string;
  dismissRevokedNotice: () => Promise<void>;
  switchHost: (hostId: string, targetHash?: string) => Promise<void>;
  renameHost: (hostId: string, alias: string) => Promise<void>;
  reconnectHost: (hostId: string) => Promise<void>;
  forgetHost: (hostId: string) => Promise<void>;
};

export function useHosts(): HostsHandle {
  const connection = useConnectionState();
  const remote = useRemoteSnapshot();
  const hubInfo = useHubInfo();
  const rawActiveId = hostIdOfConnection(connection, remote);

  if (rawActiveId === "local" && hubInfo.data?.machine) {
    if (hubInfo.data.machine.hostname) lastLocalName = hubInfo.data.machine.hostname;
    if (hubInfo.data.machine.os) lastLocalOs = hubInfo.data.machine.os;
  }

  const activeHubName = hubInfo.data?.machine?.hostname;
  const activeHubOs = hubInfo.data?.machine?.os;
  const localHubName = rawActiveId === "local" ? (activeHubName ?? lastLocalName) : lastLocalName;
  const localOs = rawActiveId === "local" ? (activeHubOs ?? lastLocalOs) : lastLocalOs;
  const revokedNotice = remote?.revokedNotice ?? connection?.revokedNotice;

  const view = useMemo(
    () => deriveMultiHostView({ connection, remote, activeHubName, activeHubOs, localHubName, localOs }),
    [connection, remote, activeHubName, activeHubOs, localHubName, localOs],
  );

  useEffect(() => {
    latestActiveHostId = view.activeHostId;
  }, [view.activeHostId]);

  return useMemo(
    () => ({
      ...view,
      revokedNotice,
      dismissRevokedNotice: dismissRevokedNoticeBridge,
      switchHost: switchHostWithRoute,
      renameHost,
      reconnectHost,
      forgetHost,
    }),
    [view, revokedNotice],
  );
}
