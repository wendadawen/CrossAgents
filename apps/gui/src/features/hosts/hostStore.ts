import { useEffect, useRef, useSyncExternalStore } from "react";
import {
  consumeProgrammaticHostSwitch,
  getSavedHostRoute,
  isHostScopedRoute,
  pendingHostSwitchTarget,
  saveHostRoute,
} from "../../lib/useHosts";
import { createWindowEventBinder } from "./model";

const RAIL_COLLAPSED_KEY = "ca.hostRailCollapsed";
export const OPEN_ADD_HOST_EVENT = "crossagents:open-add-host";

const railListeners = new Set<() => void>();
let railCollapsed = readRailCollapsed();

function readRailCollapsed(): boolean {
  if (typeof localStorage === "undefined") return false;
  try {
    return localStorage.getItem(RAIL_COLLAPSED_KEY) === "1";
  } catch {
    return false;
  }
}

function subscribeRail(listener: () => void) {
  railListeners.add(listener);
  return () => railListeners.delete(listener);
}

function getRailCollapsed(): boolean {
  return railCollapsed;
}

/** Returns whether the far-left 54px desktop host rail is currently collapsed. */
export function useHostRailCollapsed(): boolean {
  return useSyncExternalStore(subscribeRail, getRailCollapsed);
}

/** Persists and broadcasts whether the far-left desktop host rail is collapsed. */
export function setHostRailCollapsed(collapsed: boolean): void {
  railCollapsed = collapsed;
  if (typeof localStorage !== "undefined") {
    try {
      localStorage.setItem(RAIL_COLLAPSED_KEY, collapsed ? "1" : "0");
    } catch {
      // ignore storage errors
    }
  }
  railListeners.forEach((listener) => listener());
}

const modalListeners = new Set<() => void>();
let addHostOpen = false;
const openAddHostBinder = createWindowEventBinder(OPEN_ADD_HOST_EVENT, () => {
  openAddHostModal();
});

/** Opens the in-app host pairing modal from any trigger or custom event. */
export function openAddHostModal(): void {
  if (addHostOpen) return;
  addHostOpen = true;
  modalListeners.forEach((listener) => listener());
}

/** Closes the in-app host pairing modal. */
export function closeAddHostModal(): void {
  if (!addHostOpen) return;
  addHostOpen = false;
  modalListeners.forEach((listener) => listener());
}

function subscribeModal(listener: () => void) {
  if (modalListeners.size === 0) openAddHostBinder.retain();
  modalListeners.add(listener);
  return () => {
    modalListeners.delete(listener);
    if (modalListeners.size === 0) openAddHostBinder.release();
  };
}

function getAddHostOpen(): boolean {
  return addHostOpen;
}

/** Subscribes to the in-app host pairing modal open state. */
export function useAddHostModalOpen(): boolean {
  return useSyncExternalStore(subscribeModal, getAddHostOpen);
}

/** Keeps each host's last visited hash route saved and restores it on host switches. */
export function useHostRouteSync(activeHostId: string): void {
  const activeIdRef = useRef(activeHostId);
  activeIdRef.current = activeHostId;
  const trackedRef = useRef<{ hostId: string; hash: string }>({
    hostId: activeHostId,
    hash: typeof window !== "undefined" ? window.location.hash || "#/" : "#/",
  });

  useEffect(() => {
    const onHash = () => {
      const hostId = pendingHostSwitchTarget() ?? activeIdRef.current;
      const nextHash = window.location.hash || "#/";
      trackedRef.current = { hostId, hash: nextHash };
      saveHostRoute(hostId, nextHash);
    };
    window.addEventListener("hashchange", onHash);
    return () => window.removeEventListener("hashchange", onHash);
  }, []);

  useEffect(() => {
    const currentHash = window.location.hash || "#/";
    const prev = trackedRef.current;
    if (prev.hostId && prev.hostId !== activeHostId) {
      saveHostRoute(prev.hostId, prev.hash);
      const handled = consumeProgrammaticHostSwitch(activeHostId);
      if (!handled && isHostScopedRoute(currentHash)) {
        const dest = getSavedHostRoute(activeHostId) ?? "#/";
        if (window.location.hash !== dest) window.location.replace(dest);
      }
    }
    const nextHash = window.location.hash || "#/";
    trackedRef.current = { hostId: activeHostId, hash: nextHash };
    saveHostRoute(activeHostId, nextHash);
  }, [activeHostId]);
}
