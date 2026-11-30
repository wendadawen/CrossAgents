// What the 设置 → Hub page and the banners say about the local hub. Pure.
import type { HubStatus } from "../../bridge.d.ts";

/** "不到 1 分钟", "12 分钟", "3 小时 5 分", "2 天 4 小时". */
export function formatUptime(secs: number | null | undefined): string {
  if (secs == null || !Number.isFinite(secs) || secs < 0) return "—";
  const minutes = Math.floor(secs / 60);
  if (minutes < 1) return "不到 1 分钟";
  if (minutes < 60) return `${minutes} 分钟`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return minutes % 60 ? `${hours} 小时 ${minutes % 60} 分` : `${hours} 小时`;
  const days = Math.floor(hours / 24);
  return hours % 24 ? `${days} 天 ${hours % 24} 小时` : `${days} 天`;
}

/** Agents that are doing something right now (the hub's `running` or `starting`). */
export function busyAgents(agents: { status: string }[] | undefined): number {
  return (agents ?? []).filter((a) => a.status === "running" || a.status === "starting").length;
}

export type HubView = {
  state: "running" | "stopped" | "down";
  /** "在运行", "已停止" (the person stopped it), "没在运行". */
  stateWord: string;
  version: string;
  uptime: string;
  /** How many agents are working; null while the agent list is not known. */
  busy: number | null;
  /** The shipped hub's version, when it is newer than the running one. */
  update: string | null;
  canStart: boolean;
  canStop: boolean;
  canRestart: boolean;
};

export function toHubView(status: HubStatus, agents: { status: string }[] | undefined): HubView {
  const running = status.running;
  return {
    state: running ? "running" : status.manually_stopped ? "stopped" : "down",
    stateWord: running ? "在运行" : status.manually_stopped ? "已停止" : "没在运行",
    version: status.running_version ?? "—",
    uptime: running ? formatUptime(status.uptime_secs) : "—",
    busy: running && agents ? busyAgents(agents) : null,
    update: running && status.update_available ? (status.shipped_version ?? "新版本") : null,
    canStart: !running,
    canStop: running,
    canRestart: running,
  };
}

/** The banner above the window when the running hub is older than this GUI; null when it is fine. */
export function staleHubText(status: HubStatus | undefined): string | null {
  if (!status || !status.running || !status.older_than_ui) return null;
  return `后台 Hub 是旧版本 ${status.running_version ?? "?"}，部分功能用不了`;
}

/** Old hubs answer an unknown route with a bare 404; a real "not found" carries an error body. */
export const STALE_HUB_404 = "后台 Hub 版本太旧，不支持这个操作，到 设置 → Hub 重启换新";

export function isUnknownRoute(status: number, body: string): boolean {
  return status === 404 && body.trim() === "";
}

/** Whether a hub_* rejection means "not the local hub" (remote mode, or no bundled hub). */
export function isRemoteRefusal(message: string): boolean {
  return message.includes("远程模式");
}
