// The window's `bridge.connection` state, for the pages, host rail, and sidebar's mark.
// Pairing and switching go through the native/remote bridge without reloading the window;
// `onState` carries both host switches and tunnel updates.

import { useSyncExternalStore } from "react";
import type { ConnectionState } from "../bridge";
import { getBridge } from "../api";

type ConnectionBridge = NonNullable<NonNullable<ReturnType<typeof getBridge>>["connection"]>;

let activeBridge: ConnectionBridge | undefined;
let cachedState: ConnectionState | undefined;
let unsubBridge: (() => void) | undefined;
let fetched = false;
const listeners = new Set<() => void>();

function ensureBound(bridge: ConnectionBridge | undefined) {
  if (bridge === activeBridge) return;
  unsubBridge?.();
  unsubBridge = undefined;
  activeBridge = bridge;
  cachedState = undefined;
  fetched = false;
  if (!bridge) return;
  unsubBridge = bridge.onState((next) => {
    cachedState = next;
    fetched = true;
    listeners.forEach((listener) => listener());
  });
}

/** The connection state, or `undefined` where the bridge has none (a plain browser). */
export function useConnectionState(): ConnectionState | undefined {
  const bridge = getBridge()?.connection;
  ensureBound(bridge);
  return useSyncExternalStore(
    (listener) => {
      ensureBound(bridge);
      listeners.add(listener);
      if (bridge && !fetched) {
        fetched = true;
        bridge.get().then(
          (next) => {
            if (activeBridge === bridge) {
              cachedState = next;
              listeners.forEach((l) => l());
            }
          },
          () => {
            fetched = false;
          },
        );
      }
      return () => {
        listeners.delete(listener);
        if (listeners.size === 0) {
          unsubBridge?.();
          unsubBridge = undefined;
          activeBridge = undefined;
          fetched = false;
        }
      };
    },
    () => (activeBridge === bridge ? cachedState : undefined),
  );
}
