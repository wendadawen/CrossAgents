// 设置 → 连接 (docs/ARCHITECTURE.md): what the window talks to and how the tunnel stands.
// Pure: the page renders these words, the tests pin them.

import type { ConnectionState, RemoteClientSnapshot, RemoteTarget, TunnelState } from "../bridge";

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
    label: state.remote ? `远程 ${targetWords(state.remote.target)}` : "远程中心",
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
    return { text: "本机", tone: "ok", title: "这个窗口连的是本机的 hub；在设置 →「连接」里可以连到远处的中心" };
  }
  const text = words.status === "已连接" ? words.label : `${words.label} · ${words.status}`;
  // 未连接 is red even when there is no tunnel yet (a pairing saved, not started).
  const tone = words.status === "未连接" ? "danger" : words.tone;
  return { text, tone, title: [words.label, words.status, words.detail].filter(Boolean).join(" · ") };
}

/** Fixed status pill for sidebar header & collapsed desktop titlebar: 本机 / P2P 直连 / 经中继 / 连接中 / 离线. */
export function connectionPill(
  state: ConnectionState | undefined,
  snap: RemoteClientSnapshot | undefined,
): { label: string; tone: Tone; title: string } {
  if (snap) {
    const host = snap.pairing?.host ? `远程 ${snap.pairing.host}` : "远程中心";
    if (snap.phase === "revoked") {
      return { label: "离线", tone: "danger", title: snap.detail || "设备授权已被中心吊销" };
    }
    if (snap.phase === "offline") {
      return { label: "离线", tone: "danger", title: snap.detail || "与中心连接中断" };
    }
    if (snap.phase === "unpaired") {
      return { label: "离线", tone: "muted", title: snap.detail || "尚未配对中心" };
    }
    if (snap.phase === "connecting") {
      return { label: "连接中", tone: "warn", title: snap.detail || "正在连接中心…" };
    }
    if (snap.linkStatus?.kind === "relay") {
      return {
        label: "经中继",
        tone: "warn",
        title: [host, "经中继转发", snap.linkStatus.p2pNote].filter(Boolean).join(" · "),
      };
    }
    if (snap.pairing?.mode === "direct" || snap.linkStatus?.kind === "direct") {
      return { label: "HTTPS 直连", tone: "ok", title: `${host} · HTTPS 直连` };
    }
    return { label: "P2P 直连", tone: "ok", title: `${host} · P2P 直连` };
  }
  if (state?.mode === "remote") {
    const host = state.remote ? `远程 ${targetWords(state.remote.target)}` : "远程中心";
    const tunnel = state.tunnel;
    if (!tunnel || tunnel.status === "offline") {
      return { label: "离线", tone: "danger", title: [host, "离线", tunnel?.reason].filter(Boolean).join(" · ") };
    }
    if (tunnel.status === "connecting") {
      return { label: "连接中", tone: "warn", title: [host, tunnel.reason || "正在连接中心…"].filter(Boolean).join(" · ") };
    }
    if (tunnel.path === "relay") {
      return { label: "经中继", tone: "warn", title: `${host} · 经中继转发` };
    }
    if (state.remote?.via === "direct") {
      return { label: "HTTPS 直连", tone: "ok", title: `${host} · HTTPS 直连` };
    }
    return { label: "P2P 直连", tone: "ok", title: `${host} · P2P 直连` };
  }
  if (state?.mode === "local" && state.bundledHub === false) {
    return { label: "离线", tone: "danger", title: "这个安装包不带 hub：点击前往连接设置" };
  }
  return { label: "本机", tone: "ok", title: "已连接本机中心；点击查看连接设置" };
}
