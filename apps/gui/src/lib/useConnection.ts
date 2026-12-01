// The window's `bridge.connection` state, for the pages, host rail, and sidebar's mark.
// Pairing and switching go through the native/remote bridge without reloading the window;
// `onState` carries both host switches and tunnel updates.

import { useSyncExternalStore } from "react";
import type { ConnectionState } from "../bridge";
import { getBridge } from "../api";

type ConnectionBridge = NonNullable<NonNullable<ReturnType<typeof getBridge>>["connection"]>;

let activeBridge: ConnectionBridge | undefined;
let cachedState: ConnectionState | undefined;
let cachedKey = "";
let unsubBridge: (() => void) | undefined;
let fetched = false;
const listeners = new Set<() => void>();

function applyState(next: ConnectionState) {
  const key = JSON.stringify(next);
  if (key === cachedKey) return;
  cachedKey = key;
  cachedState = next;
  listeners.forEach((listener) => listener());
}

function ensureBound(bridge: ConnectionBridge | undefined) {
  if (bridge === activeBridge) return;
  unsubBridge?.();
  unsubBridge = undefined;
  activeBridge = bridge;
  cachedState = undefined;
  cachedKey = "";
  fetched = false;
  if (!bridge) return;
  unsubBridge = bridge.onState((next) => {
    fetched = true;
    applyState(next);
  });
}

function currentBridge(): ConnectionBridge | undefined {
  return getBridge()?.connection;
}

function subscribeConnection(listener: () => void) {
  const bridge = currentBridge();
  ensureBound(bridge);
  listeners.add(listener);
  if (bridge && !fetched) {
    fetched = true;
    bridge.get().then(
      (next) => {
        if (activeBridge === bridge) applyState(next);
      },
      () => {
        fetched = false;
      },
    );
  }
  return () => {
    listeners.delete(listener);
  };
}

function getConnectionSnapshot(): ConnectionState | undefined {
  ensureBound(currentBridge());
  return cachedState;
}

/** The connection state, or `undefined` where the bridge has none (a plain browser). */
export function useConnectionState(): ConnectionState | undefined {
  return useSyncExternalStore(subscribeConnection, getConnectionSnapshot);
}
