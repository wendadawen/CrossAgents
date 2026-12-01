// Pure view-model & state helpers for 设置 → 主机与连接.
// Zero React, DOM, or data-layer imports.

import type { LinkInvite } from "@bindings/LinkInvite";
import type { RemoteClientSnapshot } from "../../bridge";
import type { HostSummary } from "../../hostTypes";
import type { Tone } from "../../lib/connection.ts";
import { cleanHostName } from "../../lib/hosts.ts";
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
  if (host.kind === "local") {
    return host.status === "offline"
      ? { label: "离线", toneClass: "danger" }
      : { label: "本机", toneClass: "" };
  }
  switch (host.status) {
    case "connecting":
      return { label: "连接中", toneClass: "warn" };
    case "offline":
      return { label: "离线", toneClass: "danger" };
    case "revoked":
      return { label: "授权已吊销", toneClass: "danger" };
    case "connected":
      return host.path === "relay"
        ? { label: "中继在线", toneClass: "warn" }
        : { label: "P2P 直连", toneClass: "ok" };
  }
}

export function hostSecondaryText(host: HostSummary): string | undefined {
  if ((host.status === "offline" || host.status === "revoked" || host.status === "connecting") && host.reason?.trim()) {
    return host.reason.trim();
  }
  if (host.alias?.trim() && host.rawHost?.trim()) {
    const cleaned = cleanHostName(host.rawHost);
    if (cleaned && cleaned !== host.name) return cleaned;
  }
  if (host.kind === "remote" && host.status === "connected" && host.rttMs && host.rttMs > 0) {
    return `RTT ${host.rttMs}ms`;
  }
  return undefined;
}

export function canReconnectHost(host: HostSummary): boolean {
  return host.kind === "remote" && (host.status === "offline" || host.status === "connecting");
}

export function p2pDiagView(ls: RemoteClientSnapshot["linkStatus"]): {
  badge?: string;
  toneClass: "ok" | "warn" | "";
  note?: string;
} {
  let badge: string | undefined;
  if (ls?.kind === "p2p") {
    if (ls.p2pInfo) {
      const parts = [
        ls.p2pInfo.ipFamily !== "unknown" ? ls.p2pInfo.ipFamily : null,
        ls.p2pInfo.localType !== "unknown" || ls.p2pInfo.remoteType !== "unknown"
          ? `${ls.p2pInfo.localType} ↔ ${ls.p2pInfo.remoteType}`
          : null,
        ls.p2pInfo.rttMs > 0 ? `${ls.p2pInfo.rttMs}ms` : null,
      ].filter(Boolean);
      badge = parts.join(" · ") || "P2P 直连";
    } else {
      badge = "P2P 直连";
    }
  } else if (ls?.p2pState === "connecting") {
    badge = "正在 P2P 直连…";
  } else if (ls?.kind === "relay") {
    badge = "已回退中继";
  }

  const toneClass = ls?.kind === "p2p" ? "ok" : ls?.p2pState === "fallback" ? "warn" : "";
  const note = ls?.kind === "p2p" ? (ls.p2pInfo ? undefined : ls.p2pNote) : ls?.p2pNote;
  return { badge, toneClass, note };
}

export function inviteExpiryState(invite: LinkInvite | undefined, now: Date): { left: string; expired: boolean } {
  const left = invite ? countdown(new Date(invite.expires_at), now) : "";
  return { left, expired: !!invite && !left };
}

export function hostActionErrorText(message: string, isForbidden: boolean): string {
  return isForbidden ? `${message}（这个窗口的凭据不到 admin：在主机本机打开这一页）` : message;
}
