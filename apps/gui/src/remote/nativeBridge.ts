import {
  detectClientOs,
  TransportError,
  type EventHandle,
  type HttpMethod,
  type HttpReply,
  type HubTransport,
} from "./transportContract.ts";
import type { InvitePreview, LinkStatus, PairingRecord } from "./types.ts";

type TauriCore = {
  invoke<T>(command: string, args: Record<string, unknown>): Promise<T>;
  Channel: new <T>(onmessage: (message: T) => void) => object;
};

type ConnectReply = {
  sessionId: number;
  relay: string;
  direct: boolean;
};

type NativeLinkEvent =
  | { type: "path"; direct: boolean }
  | { type: "closed" };

type NativeSseFrame =
  | { type: "event"; data: string }
  | { type: "error"; code: string; status: number; message: string };

function getTauriCore(): TauriCore | undefined {
  if (typeof window === "undefined") return undefined;
  return (window as Window & { __TAURI__?: { core?: TauriCore } }).__TAURI__?.core;
}

export function isTauriAndroid(): boolean {
  return typeof __TARGET__ !== "undefined" && __TARGET__ === "android" && Boolean(getTauriCore());
}

function linkStatusFromDirect(direct: boolean): LinkStatus {
  return direct
    ? { kind: "p2p", p2pState: "active", p2pNote: "原生 QUIC P2P 直连" }
    : { kind: "relay", p2pState: "fallback", p2pNote: "原生 QUIC 经中继" };
}

function toTransportError(err: unknown): TransportError {
  const raw = err instanceof Error ? err.message : String(err);
  try {
    const parsed = JSON.parse(raw) as { code?: string; message?: string; status?: number };
    const code = parsed.code;
    const message = parsed.message || raw;
    if (code === "unauthorized") return new TransportError("unauthorized", message, 401);
    if (code === "cancelled") return new TransportError("cancelled", message);
    if (code === "relay_unreachable") return new TransportError("relay_unreachable", message);
    if (code === "hub_offline") return new TransportError("hub_offline", message);
    if (code === "bad_config") return new TransportError("bad_config", message);
    return new TransportError("transport", message, parsed.status ?? 0);
  } catch {
    return new TransportError("transport", raw);
  }
}

export async function nativeDecodeInvite(code: string): Promise<InvitePreview> {
  const tauri = getTauriCore();
  if (!tauri) return { ok: false, error: "当前不是 Android 原生环境" };
  try {
    return await tauri.invoke<InvitePreview>("link_decode_invite", { code: code.trim() });
  } catch (err) {
    return { ok: false, error: err instanceof Error ? err.message : String(err) };
  }
}

export async function nativeRedeemInvite(
  code: string,
  deviceName: string,
  os: string,
): Promise<PairingRecord> {
  const tauri = getTauriCore();
  if (!tauri) throw new TransportError("bad_config", "当前不是 Android 原生环境");
  const parsed = (await tauri.invoke("link_redeem_invite", {
    code: code.trim(),
    deviceName: deviceName.trim() || "我的 Android",
    os,
  })) as {
    ok: boolean;
    error?: string;
    code?: string;
    paired?: {
      device: { id: string; name: string; level?: string };
      token: string;
      host: string;
      endpoint: string;
      relay?: string | null;
      custom_relay?: boolean;
      addrs?: string[];
    };
  };
  if (!parsed.ok || !parsed.paired) {
    const message = parsed.error || "配对失败，请重试";
    if (parsed.code === "relay_unreachable") throw new TransportError("relay_unreachable", message);
    if (parsed.code === "hub_offline") throw new TransportError("hub_offline", message);
    if (parsed.code === "bad_config") throw new TransportError("bad_config", message);
    throw new TransportError("transport", message);
  }
  const p = parsed.paired;
  return {
    mode: "iroh",
    endpoint: p.endpoint,
    relay: p.relay ?? null,
    customRelay: Boolean(p.custom_relay),
    addrs: p.addrs ?? [],
    host: p.host || "CrossAgents Hub",
    deviceId: p.device.id,
    deviceName: p.device.name,
    token: p.token,
    level: p.device.level,
    pairedAt: new Date().toISOString(),
  };
}

export class TauriNativeIrohTransport implements HubTransport {
  readonly mode = "iroh" as const;
  readonly connectedRelay: string;
  private readonly sessionId: number;
  private _linkStatus: LinkStatus;
  private statusListeners = new Set<(status: LinkStatus) => void>();
  private closeListeners = new Set<() => void>();
  private closed = false;

  private constructor(sessionId: number, relay: string, direct: boolean) {
    this.sessionId = sessionId;
    this.connectedRelay = relay;
    this._linkStatus = linkStatusFromDirect(direct);
  }

  get linkStatus(): LinkStatus {
    return this._linkStatus;
  }

  onLinkStatusChange(cb: (status: LinkStatus) => void): () => void {
    this.statusListeners.add(cb);
    return () => {
      this.statusListeners.delete(cb);
    };
  }

  onClosed(cb: () => void): () => void {
    this.closeListeners.add(cb);
    return () => {
      this.closeListeners.delete(cb);
    };
  }

  private setDirect(direct: boolean) {
    const next = linkStatusFromDirect(direct);
    if (
      next.kind === this._linkStatus.kind &&
      next.p2pState === this._linkStatus.p2pState &&
      next.p2pNote === this._linkStatus.p2pNote
    ) {
      return;
    }
    this._linkStatus = next;
    this.statusListeners.forEach((cb) => cb(next));
  }

  private markClosed() {
    if (this.closed) return;
    this.closed = true;
    this.closeListeners.forEach((cb) => {
      try {
        cb();
      } catch {
        // ignore listener errors
      }
    });
  }

  static async connect(
    record: PairingRecord,
    onStage?: (detail: string) => void,
  ): Promise<TauriNativeIrohTransport> {
    const tauri = getTauriCore();
    if (!tauri) throw new TransportError("bad_config", "当前不是 Android 原生环境");
    if (!record.endpoint) throw new TransportError("bad_config", "缺少 Hub 公钥配置");
    onStage?.("正在通过原生 QUIC 连接 Hub…");

    let instance: TauriNativeIrohTransport | undefined;
    let bufferedDirect: boolean | undefined;
    let bufferedClosed = false;

    const events = new tauri.Channel<NativeLinkEvent>((event) => {
      if (event.type === "path") {
        if (instance) instance.setDirect(event.direct);
        else bufferedDirect = event.direct;
      } else if (event.type === "closed") {
        if (instance) instance.markClosed();
        else bufferedClosed = true;
      }
    });

    try {
      const reply = await tauri.invoke<ConnectReply>("link_connect", {
        config: {
          endpoint: record.endpoint,
          slotKey: record.id || record.deviceId || record.endpoint,
          relay: record.relay ?? null,
          customRelay: Boolean(record.customRelay),
          addrs: record.addrs ?? [],
          token: record.token,
          os: detectClientOs(),
        },
        events,
      });
      instance = new TauriNativeIrohTransport(reply.sessionId, reply.relay, bufferedDirect ?? reply.direct);
      if (bufferedClosed) instance.markClosed();
      return instance;
    } catch (err) {
      throw toTransportError(err);
    }
  }

  async wakeCheck(): Promise<"alive" | "dead"> {
    if (this.closed) return "dead";
    const tauri = getTauriCore();
    if (!tauri) return "dead";
    try {
      const closed = await tauri.invoke<boolean>("link_is_closed", { sessionId: this.sessionId });
      if (closed) {
        this.markClosed();
        return "dead";
      }
      let timer = 0;
      const timeout = new Promise<"dead">((resolve) => {
        timer = window.setTimeout(() => resolve("dead"), 6000);
      });
      const probe = this.request("GET", "/v1/info")
        .then((res) => (res.status === 200 ? ("alive" as const) : ("dead" as const)))
        .catch(() => "dead" as const);
      const outcome = await Promise.race([probe, timeout]);
      window.clearTimeout(timer);
      return outcome;
    } catch {
      return "dead";
    }
  }

  async request(method: HttpMethod, path: string, body?: unknown): Promise<HttpReply> {
    const tauri = getTauriCore();
    if (!tauri || this.closed) {
      throw new TransportError("hub_offline", "连接已断开");
    }
    try {
      const jsonBody = body === undefined ? null : JSON.stringify(body);
      return await tauri.invoke<HttpReply>("link_request", {
        sessionId: this.sessionId,
        method,
        path,
        body: jsonBody,
      });
    } catch (err) {
      const te = toTransportError(err);
      if (te.code === "unauthorized" || String(err).includes('"disconnected"')) {
        this.markClosed();
      }
      throw te;
    }
  }

  async subscribeEvents(
    since: number | undefined,
    onEvent: (rawJson: string) => void,
    onError: (err: TransportError) => void,
  ): Promise<EventHandle> {
    const tauri = getTauriCore();
    if (!tauri || this.closed) {
      throw new TransportError("hub_offline", "连接已断开");
    }
    let cancelled = false;
    let subId: number | undefined;

    const frames = new tauri.Channel<NativeSseFrame>((frame) => {
      if (cancelled) return;
      if (frame.type === "event") {
        onEvent(frame.data);
      } else if (frame.type === "error") {
        if (frame.code === "unauthorized") {
          this.markClosed();
          onError(new TransportError("unauthorized", frame.message, 401));
        } else {
          onError(new TransportError("transport", frame.message, frame.status));
        }
      }
    });

    try {
      subId = await tauri.invoke<number>("link_subscribe_events", {
        sessionId: this.sessionId,
        since: since ?? null,
        frames,
      });
    } catch (err) {
      throw toTransportError(err);
    }

    if (cancelled) {
      void tauri.invoke("link_unsubscribe_events", { id: subId }).catch(() => {});
    }

    return {
      cancel: () => {
        cancelled = true;
        if (subId !== undefined) {
          const id = subId;
          subId = undefined;
          void tauri.invoke("link_unsubscribe_events", { id }).catch(() => {});
        }
      },
    };
  }

  isClosed(): boolean {
    return this.closed;
  }

  async close(): Promise<void> {
    this.closed = true;
    const tauri = getTauriCore();
    if (!tauri) return;
    try {
      await tauri.invoke("link_disconnect", { sessionId: this.sessionId });
    } catch {
      // ignore close errors
    }
  }
}
