// Status pill copy for sidebar header & collapsed desktop titlebar. Pure.

import type { ConnectionState, RemoteClientSnapshot } from "../bridge";
import type { HostSummary } from "../state/hostTypes";
import { activeHostOfConnection, cleanHostName } from "./hosts.ts";

/** A colour a page gives a state; the sidebar's dot and the page's chips share it. */
export type Tone = "ok" | "warn" | "danger" | "muted";

function hostPill(hostLabel: string, active: HostSummary): { label: string; tone: Tone; title: string } {
  const host = hostLabel || "Hub";
  if (active.status === "revoked") {
    return { label: "已吊销", tone: "danger", title: [host, "已吊销", active.reason].filter(Boolean).join(" · ") };
  }
  if (active.status === "offline") {
    return { label: "离线", tone: "danger", title: [host, "离线", active.reason].filter(Boolean).join(" · ") };
  }
  if (active.status === "connecting") {
    return { label: "连接中", tone: "warn", title: [host, active.reason || "正在连接 Hub…"].filter(Boolean).join(" · ") };
  }
  if (active.path === "relay") {
    return { label: "经中继", tone: "warn", title: `${host} · 经中继转发` };
  }
  if (active.via === "direct") {
    return { label: "直连", tone: "ok", title: `${host} · 直连` };
  }
  return { label: "P2P 直连", tone: "ok", title: `${host} · P2P 直连` };
}

/** Fixed status pill for sidebar header & collapsed desktop titlebar: 直连 / P2P 直连 / 经中继 / 连接中 / 离线 / 未连接. */
export function connectionPill(
  state: ConnectionState | undefined,
  snap: RemoteClientSnapshot | undefined,
): { label: string; tone: Tone; title: string } {
  if (snap) {
    const active = snap.hosts?.find((h) => h.id === snap.activeHostId) ?? snap.hosts?.[0];
    const hostLabel = active
      ? cleanHostName(active.rawHost || active.name)
      : (snap.pairing?.host ? cleanHostName(snap.pairing.host) : "");
    const host = hostLabel || "Hub";
    if (snap.phase === "revoked" || active?.status === "revoked") {
      return { label: "已吊销", tone: "danger", title: snap.detail || active?.reason || "客户端授权已被 Hub 吊销" };
    }
    if (snap.phase === "offline" || (!snap.phase && active?.status === "offline")) {
      return { label: "离线", tone: "danger", title: snap.detail || active?.reason || "与 Hub 连接中断" };
    }
    if (snap.phase === "unpaired") {
      return { label: "未连接", tone: "muted", title: snap.detail || "尚未连接 Hub" };
    }
    if (snap.phase === "connecting") {
      return { label: "连接中", tone: "warn", title: snap.detail || active?.reason || "正在连接 Hub…" };
    }
    if (snap.linkStatus?.kind === "relay" || active?.path === "relay") {
      return {
        label: "经中继",
        tone: "warn",
        title: [host, "经中继转发", snap.linkStatus?.p2pNote].filter(Boolean).join(" · "),
      };
    }
    if (snap.pairing?.mode === "direct" || snap.linkStatus?.kind === "direct" || active?.via === "direct") {
      return { label: "直连", tone: "ok", title: `${host} · 直连` };
    }
    return { label: "P2P 直连", tone: "ok", title: `${host} · P2P 直连` };
  }
  const active = activeHostOfConnection(state);
  if (!active) {
    return { label: "未连接", tone: "muted", title: "尚未连接 Hub；点击前往连接设置" };
  }
  const hostLabel = cleanHostName(active.rawHost || active.name);
  return hostPill(hostLabel, active);
}
