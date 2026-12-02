// Desktop-shell and OS integration helpers (clipboard, external open, theme sync, notifications).

import type { CrossAgentsBridge } from "../bridge";

const bridgeNow = (): CrossAgentsBridge | undefined =>
  typeof window !== "undefined" ? window.crossagents : undefined;

export function writePlatformClipboard(text: string): Promise<void> | undefined {
  return bridgeNow()?.writeClipboard?.(text);
}

export function openExternalPath(
  scope: string,
  path: string,
  withApp?: string,
  line?: number,
): Promise<{ copy: boolean }> | undefined {
  return bridgeNow()?.openPath?.(scope, path, withApp, line);
}

export function listOpenApps(): Promise<{ id: string; label: string }[]> | undefined {
  return bridgeNow()?.listOpenApps?.();
}

export function hasListOpenApps(): boolean {
  return typeof bridgeNow()?.listOpenApps === "function";
}

export function setWindowTheme(theme: {
  dark: boolean | null;
  background: string;
  foreground: string;
}): Promise<boolean> | void | undefined {
  return bridgeNow()?.setTheme?.(theme);
}

export function notifyPlatform(notice: { title: string; body: string; agentId?: string }): void {
  bridgeNow()?.notify?.(notice);
}

export function onPlatformNoticeOpen(listener: (agentId: string) => void): (() => void) | undefined {
  return bridgeNow()?.onNoticeOpen?.(listener);
}
