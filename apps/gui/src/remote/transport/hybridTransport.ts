import type { LinkStatus } from "../types.ts";
import { WebRtcTransport } from "../webrtc.ts";
import {
  TransportError,
  type EventHandle,
  type HttpMethod,
  type HttpReply,
  type HubTransport,
} from "../transportContract.ts";

interface ManagedSse {
  lastSeq: number | undefined;
  onEvent: (rawJson: string) => void;
  onError: (err: TransportError) => void;
  handle: EventHandle | null;
  usingP2p: boolean;
  cancelled: boolean;
}

export class HybridTransport implements HubTransport {
  readonly mode = "iroh" as const;
  readonly connectedRelay: string;
  private primary: HubTransport;
  private webrtc: WebRtcTransport | null = null;
  private closed = false;
  private upgrading = false;
  private status: LinkStatus;
  private listeners = new Set<(status: LinkStatus) => void>();
  private primaryLinkUnsub: (() => void) | null = null;
  private activeSse: ManagedSse | null = null;
  private latestSeq: number | undefined;

  constructor(primary: HubTransport) {
    this.primary = primary;
    this.connectedRelay = primary.connectedRelay ?? "";
    const nativeStatus = primary.linkStatus;
    if (nativeStatus?.kind === "p2p") {
      this.status = nativeStatus;
    } else if (WebRtcTransport.isSupported()) {
      this.status = { kind: "relay", p2pState: "connecting", p2pNote: "正在尝试 P2P 直连…" };
    } else {
      this.status = nativeStatus ?? { kind: "relay", p2pState: "fallback", p2pNote: "当前环境不支持 WebRTC" };
    }
    this.primaryLinkUnsub =
      primary.onLinkStatusChange?.((next) => {
        if (this.closed) return;
        if (this.webrtc && !this.webrtc.isClosed()) return;
        if (next.kind === "p2p" || this.status.p2pState !== "connecting") {
          this.setLinkStatus(next);
        }
      }) ?? null;
    if (nativeStatus?.kind !== "p2p" && WebRtcTransport.isSupported()) {
      void this.upgradeToP2p();
    }
  }

  get linkStatus(): LinkStatus {
    return this.status;
  }

  onLinkStatusChange(cb: (status: LinkStatus) => void): () => void {
    this.listeners.add(cb);
    return () => {
      this.listeners.delete(cb);
    };
  }

  onClosed(cb: () => void): () => void {
    return this.primary.onClosed?.(cb) ?? (() => {});
  }

  private setLinkStatus(next: LinkStatus) {
    this.status = next;
    for (const cb of this.listeners) {
      try {
        cb(next);
      } catch {
        // ignore listener errors
      }
    }
  }

  private recordSeq(seq: unknown) {
    if (typeof seq !== "number" || !Number.isFinite(seq) || seq <= 0) return;
    if (seq > (this.latestSeq ?? 0)) {
      this.latestSeq = seq;
    }
    if (this.activeSse && !this.activeSse.cancelled && seq > (this.activeSse.lastSeq ?? 0)) {
      this.activeSse.lastSeq = seq;
    }
  }

  private captureReplySeq(method: HttpMethod, reply: HttpReply) {
    if (method !== "GET" || reply.status < 200 || reply.status >= 300) return;
    if (!reply.body.includes('"last_seq"') && !reply.body.includes('"seq"')) return;
    try {
      const parsed = JSON.parse(reply.body) as { last_seq?: unknown; seq?: unknown };
      this.recordSeq(parsed.last_seq ?? parsed.seq);
    } catch {
      // ignore non-JSON payload
    }
  }

  async retryP2p(): Promise<void> {
    if (this.closed || this.primary.isClosed()) return;
    if (this.webrtc && !this.webrtc.isClosed()) {
      await this.pingP2p();
      return;
    }
    if (this.primary.linkStatus?.kind === "p2p") {
      await this.pingP2p();
      return;
    }
    await this.upgradeToP2p();
  }

  async pingP2p(timeoutMs = 3000): Promise<number | null> {
    const rtc = this.webrtc;
    if (rtc && !rtc.isClosed()) {
      try {
        const rttMs = await rtc.ping(timeoutMs);
        rtc.info = { ...rtc.info, rttMs };
        this.setLinkStatus({
          kind: "p2p",
          p2pState: "active",
          p2pInfo: rtc.info,
        });
        return rttMs;
      } catch {
        this.handleP2pDropped("P2P 心跳超时，已切回经中继");
        return null;
      }
    }
    const nativeStatus = this.primary.linkStatus;
    if (nativeStatus?.kind === "p2p") {
      const t0 = performance.now();
      try {
        const reply = await Promise.race([
          this.primary.request("GET", "/v1/info"),
          new Promise<never>((_, reject) =>
            window.setTimeout(() => reject(new Error("p2p ping timeout")), timeoutMs),
          ),
        ]);
        if (reply.status >= 500) return null;
        const rttMs = Math.max(1, Math.round(performance.now() - t0));
        this.setLinkStatus({
          kind: "p2p",
          p2pState: "active",
          p2pInfo: {
            rttMs,
            localType: nativeStatus.p2pInfo?.localType ?? "iroh",
            remoteType: nativeStatus.p2pInfo?.remoteType ?? "p2p",
            ipFamily: nativeStatus.p2pInfo?.ipFamily ?? "unknown",
            hubCandidates: nativeStatus.p2pInfo?.hubCandidates ?? [],
            connectedAt: nativeStatus.p2pInfo?.connectedAt ?? Date.now(),
          },
        });
        return rttMs;
      } catch {
        return null;
      }
    }
    return null;
  }

  async wakeCheck(): Promise<"alive" | "dead"> {
    if (this.closed) return "dead";
    if (this.webrtc && !this.webrtc.isClosed()) {
      const rtt = await this.pingP2p(900);
      if (rtt !== null) return "alive";
    }
    if (this.primary.isClosed()) return "dead";
    if (this.primary.wakeCheck) {
      const outcome = await this.primary.wakeCheck();
      if (outcome === "alive" && this.primary.linkStatus?.kind !== "p2p") {
        void this.retryP2p();
      }
      return outcome;
    }
    try {
      const reply = await Promise.race([
        this.primary.request("GET", "/v1/info"),
        new Promise<never>((_, reject) =>
          window.setTimeout(() => reject(new Error("wake probe timeout")), 3500),
        ),
      ]);
      if (reply.status < 500) {
        if (this.primary.linkStatus?.kind !== "p2p") {
          void this.retryP2p();
        }
        return "alive";
      }
      return "dead";
    } catch {
      return "dead";
    }
  }

  private async upgradeToP2p(): Promise<void> {
    if (this.closed || this.upgrading || !WebRtcTransport.isSupported()) return;
    if (this.primary.isClosed()) return;
    this.upgrading = true;
    this.setLinkStatus({
      kind: "relay",
      p2pState: "connecting",
      p2pNote: "正在经中继交换 P2P 直连候选…",
    });

    try {
      const rtc = await WebRtcTransport.connect(this.primary, {
        onDrop: (reason) => this.handleP2pDropped(reason),
        onMetrics: (info) => {
          if (this.webrtc === rtc && !this.closed) {
            this.setLinkStatus({
              kind: "p2p",
              p2pState: "active",
              p2pInfo: info,
            });
          }
        },
      });
      if (this.closed) {
        await rtc.close();
        return;
      }
      this.webrtc = rtc;
      this.setLinkStatus({
        kind: "p2p",
        p2pState: "active",
        p2pInfo: rtc.info,
      });
      this.migrateSseToP2p(rtc);
    } catch (err) {
      if (this.closed) return;
      const msg = err instanceof Error ? err.message : String(err);
      this.setLinkStatus({
        kind: "relay",
        p2pState: "fallback",
        p2pNote: msg,
      });
    } finally {
      this.upgrading = false;
    }
  }

  private handleP2pDropped(reason: string) {
    if (this.closed) return;
    if (!this.webrtc) return;
    this.webrtc = null;
    this.setLinkStatus({
      kind: "relay",
      p2pState: "fallback",
      p2pNote: `${reason}，已自动回退到 iroh 经中继`,
    });
    if (this.activeSse && !this.activeSse.cancelled && this.activeSse.usingP2p) {
      this.reopenSseOnPrimary(this.activeSse);
    }
  }

  private trackEventSeq(sub: ManagedSse, rawJson: string) {
    try {
      const parsed = JSON.parse(rawJson) as { seq?: number };
      this.recordSeq(parsed.seq);
      if (typeof parsed.seq === "number" && parsed.seq > (sub.lastSeq ?? 0)) {
        sub.lastSeq = parsed.seq;
      }
    } catch {
      // ignore
    }
    sub.onEvent(rawJson);
  }

  private migrateSseToP2p(rtc: WebRtcTransport) {
    const sub = this.activeSse;
    if (!sub || sub.cancelled || sub.usingP2p) return;
    const prevHandle = sub.handle;
    const since = sub.lastSeq ?? this.latestSeq;
    void rtc
      .subscribeEvents(
        since,
        (raw) => {
          if (!sub.cancelled) this.trackEventSeq(sub, raw);
        },
        (err) => {
          if (sub.cancelled || this.activeSse !== sub) return;
          if (err.code === "unauthorized") {
            sub.onError(err);
            return;
          }
          if (this.webrtc === rtc) {
            this.handleP2pDropped(err.message);
          } else if (sub.usingP2p) {
            this.reopenSseOnPrimary(sub);
          }
        },
      )
      .then((newHandle) => {
        if (sub.cancelled || this.activeSse !== sub || this.webrtc !== rtc || rtc.isClosed()) {
          newHandle.cancel();
          return;
        }
        sub.handle = newHandle;
        sub.usingP2p = true;
        prevHandle?.cancel();
      })
      .catch(() => {
        // Keep existing iroh SSE intact
      });
  }

  private reopenSseOnPrimary(sub: ManagedSse) {
    if (sub.cancelled || this.activeSse !== sub) return;
    sub.usingP2p = false;
    sub.handle = null;
    if (this.primary.isClosed()) {
      sub.onError(new TransportError("hub_offline", "实时连接已断开"));
      return;
    }
    const since = sub.lastSeq ?? this.latestSeq;
    void this.primary
      .subscribeEvents(
        since,
        (raw) => {
          if (!sub.cancelled) this.trackEventSeq(sub, raw);
        },
        (err) => {
          if (!sub.cancelled && this.activeSse === sub && !sub.usingP2p) {
            sub.onError(err);
          }
        },
      )
      .then((handle) => {
        if (sub.cancelled || this.activeSse !== sub) {
          handle.cancel();
          return;
        }
        sub.handle = handle;
      })
      .catch((err) => {
        if (!sub.cancelled && this.activeSse === sub) {
          sub.onError(err instanceof TransportError ? err : new TransportError("transport", String(err)));
        }
      });
  }

  async request(method: HttpMethod, path: string, body?: unknown): Promise<HttpReply> {
    const rtc = this.webrtc;
    if (rtc && !rtc.isClosed()) {
      try {
        const reply = await rtc.request(method, path, body);
        this.captureReplySeq(method, reply);
        return reply;
      } catch (err) {
        const te = err instanceof TransportError ? err : new TransportError("transport", String(err));
        if (te.code === "unauthorized") throw te;
        this.handleP2pDropped(te.message);
        if (method === "GET" && !this.primary.isClosed()) {
          const reply = await this.primary.request(method, path, body);
          this.captureReplySeq(method, reply);
          return reply;
        }
        throw te;
      }
    }
    const reply = await this.primary.request(method, path, body);
    this.captureReplySeq(method, reply);
    return reply;
  }

  async subscribeEvents(
    since: number | undefined,
    onEvent: (rawJson: string) => void,
    onError: (err: TransportError) => void,
  ): Promise<EventHandle> {
    if (this.activeSse) {
      this.activeSse.cancelled = true;
      this.activeSse.handle?.cancel();
    }
    const effectiveSince = since ?? this.latestSeq;
    const sub: ManagedSse = {
      lastSeq: effectiveSince,
      onEvent,
      onError,
      handle: null,
      usingP2p: false,
      cancelled: false,
    };
    this.activeSse = sub;

    const rtc = this.webrtc;
    if (rtc && !rtc.isClosed()) {
      try {
        sub.handle = await rtc.subscribeEvents(
          effectiveSince,
          (raw) => {
            if (!sub.cancelled) this.trackEventSeq(sub, raw);
          },
          (err) => {
            if (sub.cancelled || this.activeSse !== sub) return;
            if (err.code === "unauthorized") {
              sub.onError(err);
              return;
            }
            if (this.webrtc === rtc) {
              this.handleP2pDropped(err.message);
            } else if (sub.usingP2p) {
              this.reopenSseOnPrimary(sub);
            }
          },
        );
        sub.usingP2p = true;
      } catch {
        // Fall through to primary iroh transport below.
      }
    }

    if (!sub.handle) {
      sub.handle = await this.primary.subscribeEvents(
        effectiveSince,
        (raw) => {
          if (!sub.cancelled) this.trackEventSeq(sub, raw);
        },
        (err) => {
          if (!sub.cancelled && this.activeSse === sub && !sub.usingP2p) {
            sub.onError(err);
          }
        },
      );
      sub.usingP2p = false;
    }

    return {
      cancel: () => {
        sub.cancelled = true;
        sub.handle?.cancel();
        sub.handle = null;
        if (this.activeSse === sub) this.activeSse = null;
      },
    };
  }

  isClosed(): boolean {
    if (this.closed) return true;
    const p2pAlive = Boolean(this.webrtc && !this.webrtc.isClosed());
    return !p2pAlive && this.primary.isClosed();
  }

  async close(): Promise<void> {
    this.closed = true;
    this.primaryLinkUnsub?.();
    this.primaryLinkUnsub = null;
    if (this.activeSse) {
      this.activeSse.cancelled = true;
      this.activeSse.handle?.cancel();
      this.activeSse = null;
    }
    const rtc = this.webrtc;
    this.webrtc = null;
    await Promise.all([rtc?.close(), this.primary.close()]);
  }
}
