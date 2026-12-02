import type { CrossAgentsBridge } from "../bridge";
import { getTarget, type Target } from "./target.ts";

export type WindowCommand = Parameters<NonNullable<CrossAgentsBridge["command"]>>[0];

/** What this build can do, read off the optional members of the bridge (bridge.d.ts). */
export type Can = {
  terminal: boolean;
  browser: boolean;
  connection: boolean;
  updates: boolean;
  pairing: boolean;
  notify: boolean;
  openPath: boolean;
  clipboard: boolean;
  windowCommands: boolean;
};

export const NO_CAPABILITIES: Can = {
  terminal: false,
  browser: false,
  connection: false,
  updates: false,
  pairing: false,
  notify: false,
  openPath: false,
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
    notify: typeof bridge.notify === "function",
    openPath: typeof bridge.openPath === "function",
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

/** Whether the page runs inside the Tauri desktop shell. */
export function isTauriDesktop(
  hasTauri = typeof window !== "undefined" && "__TAURI__" in window,
  target: Target = getTarget(),
): boolean {
  return hasTauri && target === "desktop";
}

/** Sends a native window command when the desktop bridge supports it. */
export function windowCommand(
  name: WindowCommand,
  bridge: CrossAgentsBridge | undefined = typeof window !== "undefined" ? window.crossagents : undefined,
): void {
  bridge?.command?.(name);
}
