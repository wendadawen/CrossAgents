// 设置 → 连接 (docs/ARCHITECTURE.md): what the window talks to and how the tunnel stands.
// Pure: the page renders these words, the tests pin them.

import type { ConnectionState, RemoteClientSnapshot, RemoteTarget, TunnelState } from "../bridge";
import type { HostSummary } from "../hostTypes";
import { cleanHostName } from "./hosts.ts";

/** A colour a page gives a state; the sidebar's dot and the page's chips share it. */
export type Tone = "ok" | "warn" | "danger" | "muted";

/** A display label for a target. */
export function targetWords(target: RemoteTarget): string {
  return target.host;
}

/** The tunnel's word, its reason, and the colour the page gives it. */
export type StatusWords = { word: string; detail?: string; tone: Tone };

/** 连接中 / 已连接 / 未连接：原因. */
export function tunnelWords(tunnel: TunnelState | undefined): StatusWords {
  if (!tunnel) return { word: "未连接", detail: "还没有隧道", tone: "muted" };
  switch (tunnel.status) {
    case "connecting":
      return { word: "连接中", tone: "warn" };
    case "connected":
      return { word: "已连接", tone: "ok" };
    case "offline": {
      const parts = [tunnel.reason ?? "隧道断开了", ...(tunnel.stopped ? ["不会再自动重连"] : [])];
      return { word: "未连接", detail: parts.join("；"), tone: "danger" };
    }
  }
}

/** What this window talks to: 本机, or 远程 host with the tunnel's state. */
export type ConnectionWords = { mode: "local" | "remote"; label: string; status: string; detail?: string; tone: Tone };

export function connectionWords(state: ConnectionState | undefined): ConnectionWords {
  if (state?.mode === "local" && state.bundledHub === false) return { mode: "local", label: "本机", status: "不带 hub", tone: "danger" };
  if (!state || state.mode === "local") return { mode: "local", label: "本机", status: "本机的 hub", tone: "ok" };
  const tunnel = tunnelWords(state.tunnel);
  return {
    mode: "remote",
    label: state.remote ? `远程 ${targetWords(state.remote.target)}` : "远程主机",
    status: tunnel.word,
    detail: tunnel.detail,
    // A saved pairing with no tunnel yet is not connected either.
    tone: tunnel.tone === "muted" ? "danger" : tunnel.tone,
  };
}

/** The sidebar's one-line mark: 本机, or 远程 host and whether it is up. */
export function markWords(state: ConnectionState | undefined): { text: string; tone: Tone; title: string } {
  const words = connectionWords(state);
  if (words.mode === "local") {
    if (state?.bundledHub === false) return { text: "本机 · 不带 hub", tone: "danger", title: "这个安装包不带 hub：在 设置 →「连接」 里连另一台电脑上的 hub" };
    return { text: "本机", tone: "ok", title: "这个窗口连的是本机的 hub；在设置 →「连接」里可以连到其他主机" };
  }
  const text = words.status === "已连接" ? words.label : `${words.label} · ${words.status}`;
  // 未连接 is red even when there is no tunnel yet (a pairing saved, not started).
  const tone = words.status === "未连接" ? "danger" : words.tone;
  return { text, tone, title: [words.label, words.status, words.detail].filter(Boolean).join(" · ") };
}

function activeHostOf(state: ConnectionState | undefined): HostSummary | undefined {
  if (!state?.hosts?.length) return undefined;
  return state.hosts.find((h) => h.id === state.activeHostId);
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
  const active = activeHostOf(state);
  const isRemote = active ? active.kind === "remote" : state?.mode === "remote";
  if (isRemote) {
    const hostLabel = active
      ? cleanHostName(active.rawHost || active.name, active.alias)
      : (state?.remote ? cleanHostName(targetWords(state.remote.target)) : "");
    const host = hostLabel ? `远程 ${hostLabel}` : "远程主机";
    const tunnel = state?.tunnel;
    if (tunnel) {
      if (tunnel.status === "offline") {
        return { label: tunnel.stopped ? "已吊销" : "离线", tone: "danger", title: [host, tunnel.stopped ? "已吊销" : "离线", tunnel.reason].filter(Boolean).join(" · ") };
      }
      if (tunnel.status === "connecting") {
        return { label: "连接中", tone: "warn", title: [host, tunnel.reason || "正在连接主机…"].filter(Boolean).join(" · ") };
      }
      if (tunnel.path === "relay") {
        return { label: "经中继", tone: "warn", title: `${host} · 经中继转发` };
      }
      if (state?.remote?.via === "direct" || active?.via === "direct") {
        return { label: "HTTPS 直连", tone: "ok", title: `${host} · HTTPS 直连` };
      }
      return { label: "P2P 直连", tone: "ok", title: `${host} · P2P 直连` };
    }
    if (active) {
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
    return { label: "离线", tone: "danger", title: `${host} · 离线` };
  }
  if ((state?.mode === "local" && state.bundledHub === false) || active?.status === "offline") {
    return { label: "离线", tone: "danger", title: "这个安装包不带 hub：点击前往连接设置" };
  }
  const localLabel = active ? cleanHostName(active.rawHost || active.name, active.alias) : "";
  return {
    label: "本机",
    tone: "ok",
    title: localLabel ? `${localLabel} · 已连接本机；点击查看连接设置` : "已连接本机；点击查看连接设置",
  };
}
