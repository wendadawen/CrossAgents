// Persistent per-plugin CLI install/upgrade progress shared across vendor tab switches.

import { useSyncExternalStore } from "react";
import { api } from "../api";
import { hubStore, onHubReset } from "./hubCacheStore";
import { onHubEvent } from "../hubEvents";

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
      installDismissTimers.set(
        plugin,
        setTimeout(() => {
          installDismissTimers.delete(plugin);
          dismissInstallJob(plugin);
        }, 5000),
      );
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
  await hubStore.plugins.refresh();
}

export function dismissInstallJob(plugin: string): void {
  clearInstallDismissTimer(plugin);
  if (!(plugin in installJobsSnapshot)) return;
  const next = { ...installJobsSnapshot };
  delete next[plugin];
  installJobsSnapshot = next;
  emitInstallJobs();
}
