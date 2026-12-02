// Status pill copy for sidebar header & collapsed desktop titlebar. Pure.

import type { ConnectionState, RemoteClientSnapshot } from "../bridge";
import type { HostSummary } from "../hostTypes";
import { activeHostOfConnection, cleanHostName } from "./hosts.ts";

/** A colour a page gives a state; the sidebar's dot and the page's chips share it. */
export type Tone = "ok" | "warn" | "danger" | "muted";

function remoteHostPill(hostLabel: string, active: HostSummary): { label: string; tone: Tone; title: string } {
  const host = hostLabel ? `远程 ${hostLabel}` : "远程主机";
  if (active.status === "revoked") {
    return { label: "已吊销", tone: "danger", title: [host, "已吊销", active.reason].filter(Boolean).join(" · ") };
  }
  if (active.status === "offline") {
    return { label: "离线", tone: "danger", title: [host, "离线", active.reason].filter(Boolean).join(" · ") };
  }
  if (active.status === "connecting") {
    return { label: "连接中", tone: "warn", title: [host, active.reason || "正在连接主机…"].filter(Boolean).join(" · ") };
  }
  if (active.path === "relay") {
    return { label: "经中继", tone: "warn", title: `${host} · 经中继转发` };
  }
  if (active.via === "direct") {
    return { label: "HTTPS 直连", tone: "ok", title: `${host} · HTTPS 直连` };
  }
  return { label: "P2P 直连", tone: "ok", title: `${host} · P2P 直连` };
}

/** Fixed status pill for sidebar header & collapsed desktop titlebar: 本机 / P2P 直连 / 经中继 / 连接中 / 离线. */
export function connectionPill(
  state: ConnectionState | undefined,
  snap: RemoteClientSnapshot | undefined,
): { label: string; tone: Tone; title: string } {
  if (snap) {
    const active = snap.hosts?.find((h) => h.id === snap.activeHostId) ?? snap.hosts?.[0];
    const hostLabel = active
      ? cleanHostName(active.rawHost || active.name, active.alias)
      : (snap.pairing?.host ? cleanHostName(snap.pairing.host) : "");
    const host = hostLabel ? `远程 ${hostLabel}` : "远程主机";
    if (snap.phase === "revoked" || active?.status === "revoked") {
      return { label: "已吊销", tone: "danger", title: snap.detail || active?.reason || "设备授权已被主机吊销" };
    }
    if (snap.phase === "offline" || (!snap.phase && active?.status === "offline")) {
      return { label: "离线", tone: "danger", title: snap.detail || active?.reason || "与主机连接中断" };
    }
    if (snap.phase === "unpaired") {
      return { label: "离线", tone: "muted", title: snap.detail || "尚未配对主机" };
    }
    if (snap.phase === "connecting") {
      return { label: "连接中", tone: "warn", title: snap.detail || active?.reason || "正在连接主机…" };
    }
    if (snap.linkStatus?.kind === "relay" || active?.path === "relay") {
      return {
        label: "经中继",
        tone: "warn",
        title: [host, "经中继转发", snap.linkStatus?.p2pNote].filter(Boolean).join(" · "),
      };
    }
    if (snap.pairing?.mode === "direct" || snap.linkStatus?.kind === "direct" || active?.via === "direct") {
      return { label: "HTTPS 直连", tone: "ok", title: `${host} · HTTPS 直连` };
    }
    return { label: "P2P 直连", tone: "ok", title: `${host} · P2P 直连` };
  }
  const active = activeHostOfConnection(state);
  if (active?.kind === "remote") {
    const hostLabel = cleanHostName(active.rawHost || active.name, active.alias);
    return remoteHostPill(hostLabel, active);
  }
  if ((state && !state.bundledHub) || active?.status === "offline") {
    return { label: "离线", tone: "danger", title: "这个安装包不带 hub：点击前往连接设置" };
  }
  const localLabel = active ? cleanHostName(active.rawHost || active.name, active.alias) : "";
  return {
    label: "本机",
    tone: "ok",
    title: localLabel ? `${localLabel} · 已连接本机；点击查看连接设置` : "已连接本机；点击查看连接设置",
  };
}
