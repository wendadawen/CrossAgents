import type {
  ConnectionState,
  CrossAgentsBridge,
  HubResponse,
  PairStep,
  RemoteClientBridge,
  RemoteClientSnapshot,
  RemotePhase,
  TunnelState,
} from "../bridge";
import {
  disableWebPush,
  enableWebPush,
  forceRefreshPwa,
  getCurrentPushEndpoint,
  getPushSupport,
  registerServiceWorker,
  sendTestPush,
} from "./push";
import {
  getAndroidKeepAliveConfig,
  requestAndroidIgnoreBatteryOptimizations,
  setKeepAlivePreference,
  syncAndroidKeepAlive,
} from "./androidKeepAlive";
import { createAndroidUpdatesBridge } from "./androidUpdater";
import { clearPairing, loadPairing, savePairing } from "./storage";
import {
  connectTransport,
  detectClientOs,
  redeemInviteWasm,
  runRelayDiagnostics,
  TransportError,
  type EventHandle,
  type HttpMethod,
  type HubTransport,
} from "./transport";
import type { LinkStatus, PairingRecord } from "./types";

const BACKOFF_MS = [1500, 3000, 5000, 10_000];
const SSE_RETRY_DELAYS_MS = [500, 1000, 2000, 4000, 8000];

function defaultDeviceName(platform: "android" | "web"): string {
  if (platform === "android") return "我的 Android";
  const os = detectClientOs();
  if (os === "ios") return "我的 iPhone";
  if (os === "android") return "我的 Android";
  return "我的浏览器";
}

function toTunnelState(
  phase: RemotePhase,
  detail: string,
  pairing: PairingRecord | null,
  linkStatus?: LinkStatus,
): TunnelState | undefined {
  if (!pairing) return undefined;
  switch (phase) {
    case "connected":
      return {
        status: "connected",
        path:
          linkStatus?.kind === "p2p"
            ? "direct"
            : linkStatus?.kind === "relay"
              ? "relay"
              : undefined,
      };
    case "connecting":
      return { status: "connecting", reason: detail };
    case "revoked":
      return { status: "offline", reason: detail, stopped: true };
    case "offline":
    case "unpaired":
      return { status: "offline", reason: detail, stopped: false };
  }
}

export function installRemoteBridge(platform: "android" | "web"): CrossAgentsBridge {
  if (window.crossagents) return window.crossagents;

  let pairing: PairingRecord | null = loadPairing();
  let phase: RemotePhase = pairing ? "connecting" : "unpaired";
  let detail = pairing ? "正在连接中心…" : "尚未配对中心";
  let linkStatus: LinkStatus | undefined;
  let connectedRelay: string | undefined;

  let transport: HubTransport | null = null;
  let sseHandle: EventHandle | null = null;
  let sseRetryTimer: number | null = null;
  let linkUnsub: (() => void) | null = null;
  let closeUnsub: (() => void) | null = null;
  let reconnectTimer: number | null = null;
  let backoffIdx = 0;
  let sseRetryAttempt = 0;
  let connectEpoch = 0;
  let lastSeq: number | undefined;
  let snapshotSeq: number | undefined;
  let eventsStarted = false;
  let hiddenAt = 0;
  let wakeChecking = false;

  const eventListeners = new Set<(data: string) => void>();
  const statusListeners = new Set<(status: string) => void>();
  const connectionListeners = new Set<(state: ConnectionState) => void>();
  const pairListeners = new Set<(step: PairStep) => void>();
  const snapshotListeners = new Set<(snap: RemoteClientSnapshot) => void>();

  let lastStatusEmitted = "";
  let lastConnectionJson = "";

  const devNameDefault = defaultDeviceName(platform);

  function buildSnapshot(): RemoteClientSnapshot {
    return {
      platform,
      phase,
      detail,
      pairing,
      linkStatus,
      connectedRelay,
    };
  }

  function buildConnectionState(): ConnectionState {
    return {
      mode: "remote",
      bundledHub: false,
      defaultDeviceName: devNameDefault,
      remote: pairing
        ? {
            target: { host: pairing.host },
            via: pairing.mode === "iroh" ? "link" : "direct",
            deviceName: pairing.deviceName,
            deviceId: pairing.deviceId,
            pairedAt: pairing.pairedAt,
          }
        : undefined,
      tunnel: toTunnelState(phase, detail, pairing, linkStatus),
    };
  }

  function currentStatusString(): string {
    switch (phase) {
      case "connected":
        return "connected";
      case "connecting":
        return "connecting";
      case "revoked":
      case "offline":
        return `offline: ${detail || "连接已断开"}`;
      case "unpaired":
        return "offline: 尚未配对中心";
    }
  }

  function notifySnapshots() {
    const snap = buildSnapshot();
    snapshotListeners.forEach((cb) => {
      try {
        cb(snap);
      } catch {
        // ignore listener errors
      }
    });
  }

  function notifyConnectionState(force = false) {
    const state = buildConnectionState();
    const key = JSON.stringify(state);
    if (!force && key === lastConnectionJson) return;
    lastConnectionJson = key;
    connectionListeners.forEach((cb) => {
      try {
        cb(state);
      } catch {
        // ignore listener errors
      }
    });
  }

  function emitStatus(force = false) {
    const next = currentStatusString();
    if (!force && next === lastStatusEmitted) return;
    lastStatusEmitted = next;
    statusListeners.forEach((cb) => {
      try {
        cb(next);
      } catch {
        // ignore listener errors
      }
    });
  }

  function setState(nextPhase: RemotePhase, nextDetail: string, forceStatus = false) {
    phase = nextPhase;
    detail = nextDetail;
    if (platform === "android") {
      syncAndroidKeepAlive({
        paired: Boolean(pairing),
        phase: nextPhase,
        host: pairing?.host,
        allowColdStart: typeof document === "undefined" || document.visibilityState !== "hidden",
      });
    }
    notifySnapshots();
    notifyConnectionState();
    emitStatus(forceStatus);
  }

  function clearReconnectTimer() {
    if (reconnectTimer !== null) {
      window.clearTimeout(reconnectTimer);
      reconnectTimer = null;
    }
  }

  function clearSseRetryTimer() {
    if (sseRetryTimer !== null) {
      window.clearTimeout(sseRetryTimer);
      sseRetryTimer = null;
    }
  }

  async function teardown() {
    clearReconnectTimer();
    clearSseRetryTimer();
    linkUnsub?.();
    linkUnsub = null;
    closeUnsub?.();
    closeUnsub = null;
    linkStatus = undefined;
    connectedRelay = undefined;
    sseHandle?.cancel();
    sseHandle = null;
    const prev = transport;
    transport = null;
    if (prev) {
      await prev.close().catch(() => {});
    }
  }

  function markRevoked(reason: string) {
    clearReconnectTimer();
    clearSseRetryTimer();
    sseHandle?.cancel();
    sseHandle = null;
    const msg = reason || "设备授权已在中心被吊销，请重新配对";
    setState("revoked", msg, true);
  }

  function scheduleReconnect(recordEpoch: number) {
    clearReconnectTimer();
    if (!pairing || phase === "revoked" || recordEpoch !== connectEpoch) return;
    const waitMs = BACKOFF_MS[Math.min(backoffIdx, BACKOFF_MS.length - 1)];
    backoffIdx = Math.min(backoffIdx + 1, BACKOFF_MS.length - 1);
    reconnectTimer = window.setTimeout(() => {
      if (pairing && phase !== "revoked" && recordEpoch === connectEpoch) {
        void connect(pairing);
      }
    }, waitMs);
  }

  function effectiveSince(): number | undefined {
    const seq = Math.max(lastSeq ?? 0, snapshotSeq ?? 0);
    return seq > 0 ? seq : undefined;
  }

  function captureSnapshotSeq(body: string) {
    if (!body.includes('"last_seq"') && !body.includes('"seq"')) return;
    try {
      const parsed = JSON.parse(body) as { last_seq?: unknown; seq?: unknown };
      const candidate =
        typeof parsed.last_seq === "number"
          ? parsed.last_seq
          : typeof parsed.seq === "number"
            ? parsed.seq
            : undefined;
      if (candidate !== undefined && Number.isFinite(candidate) && candidate > (snapshotSeq ?? 0)) {
        snapshotSeq = candidate;
      }
    } catch {
      // ignore non-JSON payload
    }
  }

  function syncHubDisplayName(nextName: string | undefined) {
    const trimmed = nextName?.trim();
    if (!trimmed || !pairing || pairing.host === trimmed) return;
    const updated: PairingRecord = { ...pairing, host: trimmed };
    pairing = updated;
    savePairing(updated);
    if (platform === "android") {
      syncAndroidKeepAlive({
        paired: true,
        phase,
        host: updated.host,
        allowColdStart: false,
      });
    }
    notifySnapshots();
    notifyConnectionState();
  }

  function syncDeviceMeta(nextName?: string, nextLevel?: PairingRecord["level"]) {
    if (!pairing) return;
    const trimmedName = nextName?.trim();
    const effectiveName = trimmedName || pairing.deviceName;
    const effectiveLevel = nextLevel || pairing.level;
    if (effectiveName === pairing.deviceName && effectiveLevel === pairing.level) return;
    const updated: PairingRecord = {
      ...pairing,
      deviceName: effectiveName,
      ...(effectiveLevel ? { level: effectiveLevel } : {}),
    };
    pairing = updated;
    savePairing(updated);
    notifySnapshots();
    notifyConnectionState();
  }

  async function refreshCurrentDeviceMeta(t: HubTransport, epoch: number) {
    if (!pairing?.deviceId) return;
    try {
      const res = await t.request("GET", "/v1/devices");
      if (epoch !== connectEpoch || transport !== t || res.status < 200 || res.status >= 300) {
        return;
      }
      const parsed = JSON.parse(res.body) as {
        devices?: Array<{ id?: string; name?: string; level?: string }>;
      };
      const self = parsed?.devices?.find((d) => d.id === pairing?.deviceId);
      if (self) syncDeviceMeta(self.name, self.level);
    } catch {
      // keep existing saved device name if /v1/devices is temporarily unavailable
    }
  }

  async function refreshHubDisplayName(t: HubTransport, epoch: number) {
    try {
      const res = await t.request("GET", "/v1/info");
      if (epoch !== connectEpoch || transport !== t || res.status < 200 || res.status >= 300) {
        return;
      }
      const parsed = JSON.parse(res.body) as { machine?: { hostname?: string } };
      syncHubDisplayName(parsed?.machine?.hostname);
    } catch {
      // keep existing saved host name if transient probe fails
    }
  }

  async function refreshHubLinkMeta(t: HubTransport, epoch: number) {
    try {
      const res = await t.request("GET", "/v1/link");
      if (epoch !== connectEpoch || transport !== t || res.status < 200 || res.status >= 300) {
        return;
      }
      const parsed = JSON.parse(res.body) as { relay_url?: string | null; addrs?: unknown };
      if (!pairing || pairing.mode !== "iroh") return;
      const nextAddrs = Array.isArray(parsed.addrs)
        ? parsed.addrs.filter((a): a is string => typeof a === "string" && a.trim().length > 0)
        : undefined;
      const nextRelay =
        typeof parsed.relay_url === "string" && parsed.relay_url.trim().length > 0
          ? parsed.relay_url.trim()
          : pairing.relay;
      const prevAddrs = pairing.addrs ?? [];
      const addrsChanged =
        nextAddrs !== undefined &&
        (nextAddrs.length !== prevAddrs.length || nextAddrs.some((a, i) => a !== prevAddrs[i]));
      const relayChanged = nextRelay !== pairing.relay;
      if (!addrsChanged && !relayChanged) return;
      const updated: PairingRecord = {
        ...pairing,
        relay: nextRelay,
        ...(nextAddrs !== undefined ? { addrs: nextAddrs } : {}),
      };
      pairing = updated;
      savePairing(updated);
      notifySnapshots();
    } catch {
      // keep existing saved link metadata if /v1/link is temporarily unavailable
    }
  }

  function handleIncomingEvent(rawJson: string) {
    try {
      const parsed = JSON.parse(rawJson) as {
        seq?: number;
        type?: string;
        data?: { id?: string; device?: { id?: string; name?: string; level?: string } };
      };
      if (typeof parsed.seq === "number") {
        if (lastSeq !== undefined && parsed.seq <= lastSeq) {
          return;
        }
        lastSeq = parsed.seq;
      }
      sseRetryAttempt = 0;
      const eventDevice = parsed.data?.device;
      if (
        parsed.type === "device.revoked" &&
        pairing?.deviceId &&
        eventDevice &&
        eventDevice.id === pairing.deviceId
      ) {
        markRevoked("该设备授权已在中心被吊销，请重新扫码配对");
        return;
      }
      if (
        parsed.type === "device.updated" &&
        pairing?.deviceId &&
        eventDevice &&
        eventDevice.id === pairing.deviceId
      ) {
        syncDeviceMeta(eventDevice.name, eventDevice.level);
      }
      if (parsed.type === "node.changed" && parsed.data?.id === "local" && transport && !transport.isClosed()) {
        void refreshHubDisplayName(transport, connectEpoch);
      }
    } catch {
      // pass raw JSON along even if shape inspection fails
    }
    eventListeners.forEach((cb) => {
      try {
        cb(rawJson);
      } catch {
        // ignore listener errors
      }
    });
  }

  async function connect(record: PairingRecord) {
    const epoch = ++connectEpoch;
    setState(
      "connecting",
      record.mode === "iroh" ? "正在经中继连接中心…" : `正在连接 ${record.host}…`,
      true,
    );
    await teardown();
    if (epoch !== connectEpoch) return;

    try {
      const t = await connectTransport(record, (stage) => {
        if (epoch === connectEpoch) {
          setState("connecting", stage);
        }
      });
      if (epoch !== connectEpoch) {
        await t.close();
        return;
      }

      transport = t;
      linkStatus = t.linkStatus;
      connectedRelay = t.connectedRelay;
      linkUnsub =
        t.onLinkStatusChange?.((status) => {
          if (epoch !== connectEpoch) return;
          linkStatus = status;
          notifySnapshots();
          notifyConnectionState();
        }) ?? null;
      closeUnsub =
        t.onClosed?.(() => {
          if (epoch !== connectEpoch || transport !== t) return;
          clearSseRetryTimer();
          sseHandle?.cancel();
          sseHandle = null;
          if (phase !== "revoked") {
            setState("offline", "连接已断开，正在重连…", true);
            scheduleReconnect(epoch);
          }
        }) ?? null;

      if (record.mode === "iroh" && t.connectedRelay && t.connectedRelay !== record.relay) {
        const updated: PairingRecord = { ...record, relay: t.connectedRelay };
        pairing = updated;
        savePairing(updated);
      }

      backoffIdx = 0;
      sseRetryAttempt = 0;
      // Attach the live SSE stream before transitioning to "connected" so prewarm and
      // open SessionView transcript fetches never open a gap before live events begin.
      await attachEventStream(t, epoch, 0);
      if (epoch !== connectEpoch || transport !== t) return;
      setState("connected", "", true);
      void refreshHubDisplayName(t, epoch);
      void refreshCurrentDeviceMeta(t, epoch);
      void refreshHubLinkMeta(t, epoch);
    } catch (err) {
      if (epoch !== connectEpoch) return;
      const te = err instanceof TransportError ? err : new TransportError("hub_offline", String(err));
      if (te.code === "unauthorized") {
        markRevoked(te.message);
      } else {
        setState("offline", te.message || "连接中心失败，正在重连…", true);
        scheduleReconnect(epoch);
      }
    }
  }

  async function attachEventStream(t: HubTransport, epoch: number, attempt: number): Promise<void> {
    if (epoch !== connectEpoch || transport !== t || t.isClosed()) return;
    clearSseRetryTimer();
    sseHandle?.cancel();
    sseHandle = null;

    const handleStreamFailure = (err: TransportError, fallbackMsg: string) => {
      if (epoch !== connectEpoch) return;
      if (err.code === "unauthorized") {
        markRevoked(err.message);
        return;
      }
      if (!t.isClosed() && transport === t && sseRetryAttempt < SSE_RETRY_DELAYS_MS.length) {
        const delayMs = SSE_RETRY_DELAYS_MS[sseRetryAttempt];
        sseRetryAttempt += 1;
        const nextAttempt = sseRetryAttempt;
        sseRetryTimer = window.setTimeout(() => {
          sseRetryTimer = null;
          void attachEventStream(t, epoch, nextAttempt);
        }, delayMs);
        return;
      }
      setState("offline", err.message || fallbackMsg, true);
      scheduleReconnect(epoch);
    };

    try {
      const handle = await t.subscribeEvents(
        effectiveSince(),
        (raw) => {
          if (epoch === connectEpoch) handleIncomingEvent(raw);
        },
        (err) => handleStreamFailure(err, "实时连接已断开，正在重连…"),
      );
      if (epoch !== connectEpoch || transport !== t) {
        handle.cancel();
        return;
      }
      sseHandle = handle;
      if (attempt > 0 && phase === "connected") {
        emitStatus(true);
      }
    } catch (err) {
      const te = err instanceof TransportError ? err : new TransportError("hub_offline", String(err));
      handleStreamFailure(te, "实时事件流连接失败，正在重连…");
    }
  }

  async function reconnectNow() {
    if (!pairing) {
      setState("unpaired", "尚未配对中心", true);
      return;
    }
    backoffIdx = 0;
    await connect(pairing);
  }

  async function pairWithRecord(record: PairingRecord) {
    pairing = record;
    savePairing(record);
    lastSeq = undefined;
    snapshotSeq = undefined;
    backoffIdx = 0;
    notifySnapshots();
    notifyConnectionState(true);
    await connect(record);
  }

  async function forgetPairing() {
    connectEpoch++;
    await teardown();
    clearPairing();
    pairing = null;
    lastSeq = undefined;
    snapshotSeq = undefined;
    backoffIdx = 0;
    if (platform === "android") {
      syncAndroidKeepAlive({ paired: false, phase: "unpaired", allowColdStart: false });
    }
    setState("unpaired", "尚未配对中心", true);
  }

  async function onWake(forceProbe: boolean) {
    if (document.visibilityState === "hidden") {
      hiddenAt = Date.now();
      return;
    }
    if (platform === "web") {
      void registerServiceWorker();
    }
    if (platform === "android") {
      syncAndroidKeepAlive({
        paired: Boolean(pairing),
        phase,
        host: pairing?.host,
        allowColdStart: true,
      });
      notifySnapshots();
    }
    if (!pairing || phase === "revoked" || phase === "connecting" || wakeChecking) return;
    const cur = transport;
    if (!cur || cur.isClosed()) {
      await reconnectNow();
      return;
    }
    const sleptMs = hiddenAt > 0 ? Date.now() - hiddenAt : 0;
    hiddenAt = 0;
    const probeThresholdMs = platform === "android" ? 15_000 : 3000;
    if ((forceProbe || sleptMs >= probeThresholdMs) && cur.wakeCheck) {
      wakeChecking = true;
      try {
        const result = await cur.wakeCheck();
        if (transport !== cur) return;
        if (result === "dead") {
          await reconnectNow();
          return;
        }
        if (!sseHandle) {
          void attachEventStream(cur, connectEpoch, 0);
        }
      } finally {
        wakeChecking = false;
      }
    } else {
      if (!sseHandle) {
        void attachEventStream(cur, connectEpoch, 0);
      }
      if (cur.linkStatus && cur.linkStatus.kind !== "p2p") {
        void cur.retryP2p?.();
      }
    }
  }

  document.addEventListener("visibilitychange", () => {
    void onWake(false);
  });
  window.addEventListener("pageshow", () => {
    void onWake(true);
  });
  window.addEventListener("online", () => {
    void onWake(true);
  });

  if (platform === "web") {
    void registerServiceWorker();
    navigator.serviceWorker?.addEventListener("message", (ev: MessageEvent) => {
      const msg = ev.data as { type?: string; question_id?: string; agent_id?: string; hash?: string } | undefined;
      if (msg?.type !== "OPEN_QUESTION") return;
      if (msg.hash) {
        window.location.hash = msg.hash.replace(/^#/, "");
      } else if (msg.agent_id && msg.question_id) {
        window.location.hash = `/s/${encodeURIComponent(msg.agent_id)}/questions/${encodeURIComponent(msg.question_id)}`;
      } else if (msg.agent_id) {
        window.location.hash = `/s/${encodeURIComponent(msg.agent_id)}`;
      }
    });
  }

  const remoteClient: RemoteClientBridge = {
    platform,
    getSnapshot: buildSnapshot,
    onSnapshot(listener) {
      snapshotListeners.add(listener);
      return () => snapshotListeners.delete(listener);
    },
    pairWithRecord,
    reconnectNow,
    async retryP2p() {
      await transport?.retryP2p?.();
    },
    async pingP2p() {
      return (await transport?.pingP2p?.()) ?? null;
    },
    runRelayDiagnostics: (preferredRelay) => runRelayDiagnostics(preferredRelay ?? pairing?.relay),
    getPushSupport,
    getCurrentPushEndpoint,
    async enableWebPush() {
      if (!transport) throw new Error("尚未连接中心");
      return enableWebPush(transport);
    },
    async disableWebPush() {
      await disableWebPush(transport);
    },
    async sendTestPush(endpoint) {
      if (!transport) throw new Error("尚未连接中心");
      return sendTestPush(transport, endpoint);
    },
    forceRefreshPwa,
    ...(platform === "android"
      ? {
          getKeepAliveConfig: getAndroidKeepAliveConfig,
          setKeepAliveEnabled(enabled: boolean) {
            setKeepAlivePreference(enabled);
            syncAndroidKeepAlive({
              paired: Boolean(pairing),
              phase,
              host: pairing?.host,
              allowColdStart: true,
            });
            notifySnapshots();
          },
          requestIgnoreBatteryOptimizations: requestAndroidIgnoreBatteryOptimizations,
        }
      : {}),
  };

  const bridge: CrossAgentsBridge = {
    connection: {
      async get() {
        return buildConnectionState();
      },
      async pairCode(code, deviceName) {
        const emitStep = (step: PairStep) => pairListeners.forEach((cb) => cb(step));
        emitStep("redeem");
        const record = await redeemInviteWasm(code.trim(), deviceName.trim() || devNameDefault);
        emitStep("forward");
        await pairWithRecord(record);
        emitStep("check");
        return buildConnectionState();
      },
      async use(mode) {
        if (mode === "local") {
          throw new Error("移动端 / 网页端不包含本机 Hub，只能连接远程中心");
        }
        await reconnectNow();
        return buildConnectionState();
      },
      async reconnect() {
        await reconnectNow();
        return buildConnectionState();
      },
      async forget() {
        await forgetPairing();
        return buildConnectionState();
      },
      onState(listener) {
        connectionListeners.add(listener);
        return () => connectionListeners.delete(listener);
      },
      onPairStep(listener) {
        pairListeners.add(listener);
        return () => pairListeners.delete(listener);
      },
    },
    async request(method, path, body): Promise<HubResponse> {
      const cur = transport;
      if (!cur || cur.isClosed()) {
        if (pairing && phase !== "revoked" && phase !== "connecting") {
          void connect(pairing);
        }
        throw new Error(detail || "尚未连接到中心");
      }
      let parsed: unknown = undefined;
      if (body !== null) {
        try {
          parsed = JSON.parse(body);
        } catch {
          parsed = body;
        }
      }
      try {
        const res = await cur.request(method as HttpMethod, path, parsed);
        if (method === "GET" && res.status >= 200 && res.status < 300) {
          captureSnapshotSeq(res.body);
        }
        const cleanPath = path.split("?")[0];
        if (res.status >= 200 && res.status < 300 && (cleanPath === "/v1/info" || cleanPath === "/v1/hub/name")) {
          try {
            const info = JSON.parse(res.body) as { machine?: { hostname?: string } };
            syncHubDisplayName(info?.machine?.hostname);
          } catch {
            // ignore non-JSON payload
          }
        }
        return res;
      } catch (err) {
        const te = err instanceof TransportError ? err : new TransportError("transport", String(err));
        if (te.code === "unauthorized") {
          markRevoked(te.message);
        } else if (cur.isClosed() && pairing && phase !== "revoked") {
          setState("offline", te.message || "连接已断开，正在重连…", true);
          scheduleReconnect(connectEpoch);
        }
        if (method === "POST" && te.code !== "unauthorized" && !te.status) {
          return {
            status: 0,
            body: JSON.stringify({
              error: {
                code: "outcome_unknown",
                message: te.message || "请求未收到中心回复，消息可能已经送达",
              },
            }),
          };
        }
        throw new Error(te.message);
      }
    },
    startEvents() {
      eventsStarted = true;
      emitStatus(true);
      if (pairing && !transport && phase !== "connecting") {
        void connect(pairing);
      }
    },
    onEvent(listener) {
      eventListeners.add(listener);
      return () => eventListeners.delete(listener);
    },
    onStatus(listener) {
      statusListeners.add(listener);
      if (eventsStarted) {
        try {
          listener(currentStatusString());
        } catch {
          // ignore
        }
      }
      return () => statusListeners.delete(listener);
    },
    async writeClipboard(text) {
      if (navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(text);
        return;
      }
      throw new Error("当前环境不支持剪贴板写入");
    },
    setTheme({ dark, background }) {
      const systemDark = typeof matchMedia !== "undefined" ? matchMedia("(prefers-color-scheme: dark)").matches : false;
      const isDark = dark === null ? systemDark : dark;
      const color = background || (isDark ? "#111113" : "#f5f5f7");
      let meta = document.querySelector<HTMLMetaElement>('meta[name="theme-color"]:not([media])');
      if (!meta) {
        meta = document.createElement("meta");
        meta.name = "theme-color";
        document.head.appendChild(meta);
      }
      meta.content = color;
      return Promise.resolve(systemDark);
    },
    remoteClient,
    updates: platform === "android" ? createAndroidUpdatesBridge() : undefined,
  };

  window.crossagents = bridge;
  if (pairing) {
    void connect(pairing);
  }
  return bridge;
}
