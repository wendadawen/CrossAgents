import type { HostSummary } from "../../state/hostTypes";

export type HostStatusTone = "ok" | "relay" | "connecting" | "offline";

/** Maps a host's link state to a semantic UI tone. */
export function hostStatusTone(host: HostSummary | undefined): HostStatusTone {
  if (!host || host.status === "offline" || host.status === "revoked") return "offline";
  if (host.status === "connecting") return "connecting";
  if (host.status === "connected" && host.path === "relay") return "relay";
  return "ok";
}

/** Returns a factual, concise status string for a host without local/remote dualism. */
export function hostStatusText(host: HostSummary | undefined): string {
  if (!host) return "未连接";
  if (host.status === "offline") return "离线";
  if (host.status === "revoked") return "授权已吊销";
  if (host.status === "connecting") return "连接中";
  if (host.path === "relay") return "中继在线";
  if (host.via === "direct") return "直连";
  const rtt = typeof host.rttMs === "number" && host.rttMs > 0 ? ` · ${Math.round(host.rttMs)}ms` : "";
  return `P2P 直连${rtt}`;
}

/** Whether the 1-click HostRail expand button should be shown to reverse collapse. */
export function shouldShowRailExpandTrigger(input: {
  narrow: boolean;
  isMultiHost: boolean;
  railCollapsed: boolean;
  forceShow?: boolean;
}): boolean {
  if (!input.isMultiHost || !input.railCollapsed) return false;
  return input.forceShow ? true : !input.narrow;
}

/** Formats the 1-based host switch shortcut (`⌘1` / `Ctrl+1`). */
export function hostShortcutLabel(index: number, mac: boolean): string {
  if (index < 0 || index >= 9) return "";
  return `${mac ? "⌘" : "Ctrl+"}${index + 1}`;
}

/** Builds the hover tooltip text for a desktop host rail tile. */
export function hostRailTooltip(host: HostSummary, index: number, mac: boolean): string {
  return [host.name, hostStatusText(host), hostShortcutLabel(index, mac)].filter(Boolean).join(" · ");
}

/** Formats the cross-host waiting banner summary when background hosts need attention. */
export function crossHostWaitLabel(hosts: readonly HostSummary[], total: number): string | null {
  if (hosts.length === 0 || total <= 0) return null;
  const first = hosts[0];
  if (hosts.length === 1) return `${first.name} · ${first.waitingCount} 项等你`;
  return `${first.name} 等 ${hosts.length} 个 Hub · ${total} 项等你`;
}

/** Counts hosts currently in a connected state. */
export function onlineHostCount(hosts: readonly HostSummary[]): number {
  return hosts.filter((h) => h.status === "connected").length;
}

export type WindowEventTargetLike = {
  addEventListener(type: string, fn: () => void): void;
  removeEventListener(type: string, fn: () => void): void;
};

/** Reference-counted singleton window event binder so listeners deduplicate and detach on zero subscribers. */
export function createWindowEventBinder(
  eventName: string,
  handler: () => void,
  getTarget: () => WindowEventTargetLike | undefined = () =>
    typeof window !== "undefined" ? window : undefined,
) {
  let bound = false;
  return {
    retain() {
      if (bound) return;
      const target = getTarget();
      if (!target) return;
      target.addEventListener(eventName, handler);
      bound = true;
    },
    release() {
      if (!bound) return;
      const target = getTarget();
      target?.removeEventListener(eventName, handler);
      bound = false;
    },
    isBound: () => bound,
  };
}
