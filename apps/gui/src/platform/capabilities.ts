import type { CrossAgentsBridge } from "../bridge";

/** What this build can do, read off the optional members of the bridge (bridge.d.ts). */
export type Can = {
  terminal: boolean;
  browser: boolean;
  connection: boolean;
  updates: boolean;
  pairing: boolean;
  extensions: boolean;
  notify: boolean;
  openPath: boolean;
  pickFolder: boolean;
  clipboard: boolean;
  windowCommands: boolean;
};

export const NO_CAPABILITIES: Can = {
  terminal: false,
  browser: false,
  connection: false,
  updates: false,
  pairing: false,
  extensions: false,
  notify: false,
  openPath: false,
  pickFolder: false,
  clipboard: false,
  windowCommands: false,
};

export function capabilitiesOf(bridge: CrossAgentsBridge | undefined | null): Can {
  if (!bridge) return NO_CAPABILITIES;
  return {
    terminal: typeof bridge.terminalStart === "function" && typeof bridge.onTerminal === "function",
    browser: Boolean(bridge.browser || bridge.nativeBrowser),
    connection: Boolean(bridge.connection),
    updates: Boolean(bridge.updates),
    pairing: Boolean(bridge.remoteClient),
    extensions: Boolean(bridge.extensions),
    notify: typeof bridge.notify === "function",
    openPath: typeof bridge.openPath === "function",
    pickFolder: typeof bridge.pickFolder === "function",
    clipboard: typeof bridge.writeClipboard === "function",
    windowCommands: typeof bridge.command === "function",
  };
}

let cached: { bridge: CrossAgentsBridge | undefined; can: Can } | null = null;

/** Capabilities of the installed bridge; the same object while the bridge is the same. */
export function getCapabilities(): Can {
  const bridge = typeof window === "undefined" ? undefined : window.crossagents;
  if (!cached || cached.bridge !== bridge) cached = { bridge, can: capabilitiesOf(bridge) };
  return cached.can;
}
