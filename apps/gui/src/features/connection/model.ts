// Pure view-model & state helpers for 设置 → 我的连接.
// Zero React, DOM, or data-layer imports.

import type { LinkInvite } from "@bindings/LinkInvite";
import type { RemoteClientSnapshot } from "../../bridge";
import type { HostSummary } from "../../state/hostTypes";
import type { Tone } from "../../lib/connection.ts";
import { countdown } from "../../lib/link.ts";

export function relayHostLabel(url?: string | null): string {
  if (!url) return "";
  try {
    return new URL(url).host;
  } catch {
    return url;
  }
}

export function toneChipClass(tone: Tone): "danger" | "warn" | "ok" | "" {
  if (tone === "danger") return "danger";
  if (tone === "warn") return "warn";
  if (tone === "ok") return "ok";
  return "";
}

export function hostStatusBadge(host: HostSummary): { label: string; toneClass: "ok" | "warn" | "danger" | "" } {
  switch (host.status) {
    case "connecting":
      return { label: "连接中", toneClass: "warn" };
    case "offline":
      return { label: "离线", toneClass: "danger" };
    case "revoked":
      return { label: "授权已吊销", toneClass: "danger" };
    case "connected":
      if (host.path === "relay") return { label: "中继在线", toneClass: "warn" };
      if (host.via === "direct") return { label: "直连", toneClass: "ok" };
      return { label: "P2P 直连", toneClass: "ok" };
  }
}

export function hostSecondaryText(host: HostSummary): string | undefined {
  if ((host.status === "offline" || host.status === "revoked" || host.status === "connecting") && host.reason?.trim()) {
    return host.reason.trim();
  }
  if (host.status === "connected" && host.rttMs && host.rttMs > 0) {
    return `RTT ${host.rttMs}ms`;
  }
  return undefined;
}

export function canReconnectHost(host: HostSummary): boolean {
  return host.status === "offline" || host.status === "connecting";
}

export function p2pDiagView(ls: RemoteClientSnapshot["linkStatus"]): {
  badge?: string;
  toneClass: "ok" | "warn" | "";
  note?: string;
} {
  let badge: string | undefined;
  if (ls?.kind === "p2p") {
    badge = "P2P 直连";
  } else if (ls?.p2pState === "connecting") {
    badge = "正在连接…";
  } else if (ls?.kind === "relay") {
    badge = "经中继转发";
  }

  const toneClass = ls?.kind === "p2p" ? "ok" : ls?.p2pState === "fallback" ? "warn" : "";
  return { badge, toneClass, note: ls?.p2pNote };
}

export function inviteExpiryState(invite: LinkInvite | undefined, now: Date): { left: string; expired: boolean } {
  const left = invite ? countdown(new Date(invite.expires_at), now) : "";
  return { left, expired: !!invite && !left };
}

export function hostActionErrorText(message: string, isForbidden: boolean): string {
  return isForbidden
    ? `${message}（当前客户端在此 Hub 没有管理员权限，请换一个有管理员权限的客户端，或在该 Hub 所在机器的终端操作）`
    : message;
}
