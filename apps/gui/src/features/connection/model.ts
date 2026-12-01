// Pure view-model & state helpers for 设置 → 连接.
// Zero React, DOM, or data-layer imports.

import type { LinkInvite } from "@bindings/LinkInvite";
import type { ConnectionState, RemoteClientSnapshot } from "../../bridge";
import type { Tone } from "../../lib/connection.ts";
import { countdown } from "../../lib/link.ts";
import { when } from "../../lib/time.ts";

/** What the person came to do: join a centre, or let other machines join this one. */
export type Goal = "join" | "host";

export function resolveEffectiveState(state: ConnectionState, liveHost?: string | null): ConnectionState {
  const host = liveHost?.trim();
  if (state.mode === "remote" && state.remote && host && host !== state.remote.target.host) {
    return { ...state, remote: { ...state.remote, target: { ...state.remote.target, host } } };
  }
  return state;
}

export function inferDefaultGoal(input: {
  isPairingClient: boolean;
  mode: ConnectionState["mode"];
  bundledHub?: boolean;
  hasPairedRemote: boolean;
}): Goal {
  const canHost = !input.isPairingClient && input.mode === "local" && !!input.bundledHub;
  return canHost && !input.hasPairedRemote ? "host" : "join";
}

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

export function nodeStatusChip(nodeStatus?: string): { label: string; toneClass: "ok" | "danger" | "warn" | "" } | undefined {
  if (!nodeStatus) return undefined;
  const toneClass =
    nodeStatus === "connected"
      ? "ok"
      : nodeStatus === "unsupported" || nodeStatus === "missing" || nodeStatus.startsWith("error")
        ? "danger"
        : nodeStatus === "connecting"
          ? "warn"
          : "";
  const label =
    nodeStatus === "connected"
      ? "已接入"
      : nodeStatus === "connecting"
        ? "接入中"
        : nodeStatus === "disabled"
          ? "已关闭"
          : nodeStatus === "unsupported"
            ? "需更新中心"
            : nodeStatus === "missing"
              ? "缺少组件"
              : "离线";
  return { label, toneClass };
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

export function formatPairedDeviceSummary(paired: NonNullable<ConnectionState["remote"]>): string {
  const viaSuffix = paired.via === "link" ? " · 内置打洞" : paired.via === "direct" ? " · HTTPS 直连" : "";
  return `配对设备：${paired.deviceName} · 配对于 ${when(paired.pairedAt)}${viaSuffix}`;
}

export function hostActionErrorText(message: string, isForbidden: boolean): string {
  return isForbidden ? `${message}（这个窗口的凭据不到 admin：在中心本机打开这一页）` : message;
}
