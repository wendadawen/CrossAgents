import type {
  ConnectionState,
  CrossAgentsBridge,
  HubResponse,
  PairStep,
  RemoteClientBridge,
  RemoteClientSnapshot,
  RemotePhase,
} from "../bridge";
import type { HostSummary } from "../hostTypes";
import { getAndroidKeepAliveConfig, requestAndroidIgnoreBatteryOptimizations, setKeepAlivePreference, syncAndroidKeepAlive } from "./androidKeepAlive";
import { createAndroidUpdatesBridge } from "./androidUpdater";
import { applySlotInfoBody, captureSnapshotSeq, clearSlotTimers, createSlot, refreshSlotHubStatus, refreshSlotPairingMeta, slotToHostSummary, STATUS_REFRESH_EVENTS, teardownSlot, toTunnelState, type HubSlot, type SlotSyncCallbacks } from "./hubSlot";
import { disableWebPush, enableWebPush, forceRefreshPwa, getCurrentPushEndpoint, getPushSupport, registerServiceWorker, sendTestPush } from "./push";
import { cleanHostName, loadHubStore, removeHubRecord, renameHubRecord, saveHubStore, setActiveHubId, upsertHubRecord } from "./storage";
import { connectTransport, detectClientOs, redeemInviteWasm, runRelayDiagnostics, TransportError, type HttpMethod, type HubTransport } from "./transport";
import type { HubStore, PairingRecord } from "./types";

const BACKOFF_MS = [1500, 3000, 5000, 10_000];
const SSE_RETRY_DELAYS_MS = [500, 1000, 2000, 4000, 8000];
const BG_PAUSE_GRACE_MS = 15_000;
const STATUS_DEBOUNCE_MS = 250;

function defaultDeviceName(platform: "android" | "web"): string {
  if (platform === "android") return "我的 Android";
  const os = detectClientOs();
  if (os === "ios") return "我的 iPhone";
  if (os === "android") return "我的 Android";
  return "我的浏览器";
}

export function installRemoteBridge(platform: "android" | "web"): CrossAgentsBridge {
  if (window.crossagents) return window.crossagents;

  let store: HubStore = loadHubStore();
  const slots = new Map<string, HubSlot>();
  for (const rec of store.hubs) {
    const slot = createSlot(rec);
    slots.set(slot.id, slot);
  }
  let activeId = store.activeId && slots.has(store.activeId) ? store.activeId : (store.hubs[0]?.id ?? "");

  let eventsStarted = false;
  let hiddenAt = 0;
  let backgroundPauseTimer: number | null = null;

  const eventListeners = new Set<(data: string) => void>();
  const statusListeners = new Set<(status: string) => void>();
  const connectionListeners = new Set<(state: ConnectionState) => void>();
  const pairListeners = new Set<(step: PairStep) => void>();
  const snapshotListeners = new Set<(snap: RemoteClientSnapshot) => void>();

  let lastStatusEmitted = "";
  let lastConnectionJson = "";
  const devNameDefault = defaultDeviceName(platform);

  const getActiveSlot = (): HubSlot | null => (activeId ? (slots.get(activeId) ?? null) : null);

  function buildHosts(): HostSummary[] {
    const list: HostSummary[] = [];
    for (const h of store.hubs) {
      const slot = h.id ? slots.get(h.id) : undefined;
      if (slot) list.push(slotToHostSummary(slot));
    }
    return list;
  }

  function buildSnapshot(): RemoteClientSnapshot {
    const active = getActiveSlot();
    return {
      platform,
      phase: active ? active.phase : "unpaired",
      detail: active ? active.detail : "尚未配对中心",
      pairing: active ? active.record : null,
      activeHostId: active?.id,
      hosts: buildHosts(),
      linkStatus: active?.linkStatus,
      connectedRelay: active?.connectedRelay,
    };
  }

  function buildConnectionState(): ConnectionState {
    const active = getActiveSlot();
    const r = active?.record ?? null;
    return {
      mode: "remote",
      bundledHub: false,
      activeHostId: active?.id,
      hosts: buildHosts(),
      defaultDeviceName: devNameDefault,
      remote: r
        ? {
            target: { host: cleanHostName(r.host, r.alias) || r.host },
            via: r.mode === "iroh" ? "link" : "direct",
            deviceName: r.deviceName,
            deviceId: r.deviceId,
            pairedAt: r.pairedAt,
          }
        : undefined,
      tunnel: active ? toTunnelState(active.phase, active.detail, active.record, active.linkStatus) : undefined,
    };
  }

  function currentStatusString(): string {
    const active = getActiveSlot();
    if (!active) return "offline: 尚未配对中心";
    switch (active.phase) {
      case "connected":
        return "connected";
      case "connecting":
        return "connecting";
      case "revoked":
      case "offline":
        return `offline: ${active.detail || "连接已断开"}`;
      case "unpaired":
        return "offline: 尚未配对中心";
    }
  }

  function notifySnapshots() {
    const snap = buildSnapshot();
    snapshotListeners.forEach((cb) => {
      try { cb(snap); } catch { /* ignore */ }
    });
  }

  function notifyConnectionState(force = false) {
    const state = buildConnectionState();
    const key = JSON.stringify(state);
    if (!force && key === lastConnectionJson) return;
    lastConnectionJson = key;
    connectionListeners.forEach((cb) => {
      try { cb(state); } catch { /* ignore */ }
    });
  }

  function emitStatus(force = false) {
    const next = currentStatusString();
    if (!force && next === lastStatusEmitted) return;
    lastStatusEmitted = next;
    statusListeners.forEach((cb) => {
      try { cb(next); } catch { /* ignore */ }
    });
  }

  function syncKeepAliveForActive(allowColdStart: boolean) {
    if (platform !== "android") return;
    const active = getActiveSlot();
    syncAndroidKeepAlive({
      paired: slots.size > 0,
      phase: active ? active.phase : "unpaired",
      host: active ? cleanHostName(active.record.host, active.record.alias) : undefined,
      allowColdStart,
    });
  }

  function setSlotState(slot: HubSlot, nextPhase: RemotePhase, nextDetail: string, forceStatus = false) {
    slot.phase = nextPhase;
    slot.detail = nextDetail;
    if (slot.id === activeId) {
      syncKeepAliveForActive(typeof document === "undefined" || document.visibilityState !== "hidden");
    }
    notifySnapshots();
    notifyConnectionState();
    if (slot.id === activeId) emitStatus(forceStatus);
  }

  function persistSlotRecord(slot: HubSlot, patch: Partial<PairingRecord>) {
    slot.record = { ...slot.record, ...patch, id: slot.id };
    store = upsertHubRecord(store, slot.record, false);
    saveHubStore(store);
    if (slot.id === activeId) syncKeepAliveForActive(false);
    notifySnapshots();
    notifyConnectionState();
  }

  function syncDeviceMeta(slot: HubSlot, nextName?: string, nextLevel?: PairingRecord["level"]) {
    const effectiveName = nextName?.trim() || slot.record.deviceName;
    const effectiveLevel = nextLevel || slot.record.level;
    if (effectiveName === slot.record.deviceName && effectiveLevel === slot.record.level) return;
    persistSlotRecord(slot, {
      deviceName: effectiveName,
      ...(effectiveLevel ? { level: effectiveLevel } : {}),
    });
  }

  function slotCallbacks(slot: HubSlot, t: HubTransport, epoch: number): SlotSyncCallbacks {
    return {
      isCurrent: () => epoch === slot.epoch && slot.transport === t && slots.has(slot.id),
      persist: (patch) => persistSlotRecord(slot, patch),
      onChange: () => {
        notifySnapshots();
        notifyConnectionState();
      },
    };
  }

  function markSlotRevoked(slot: HubSlot, reason: string) {
    clearSlotTimers(slot);
    slot.sseHandle?.cancel();
    slot.sseHandle = null;
    setSlotState(slot, "revoked", reason || "设备授权已在中心被吊销，请重新配对", true);
  }

  function scheduleSlotReconnect(slot: HubSlot, recordEpoch: number) {
    if (slot.reconnectTimer !== null) {
      window.clearTimeout(slot.reconnectTimer);
      slot.reconnectTimer = null;
    }
    if (!slots.has(slot.id) || slot.phase === "revoked" || slot.pausedByBackground || recordEpoch !== slot.epoch) {
      return;
    }
    const waitMs = BACKOFF_MS[Math.min(slot.backoffIdx, BACKOFF_MS.length - 1)];
    slot.backoffIdx = Math.min(slot.backoffIdx + 1, BACKOFF_MS.length - 1);
    slot.reconnectTimer = window.setTimeout(() => {
      slot.reconnectTimer = null;
      if (slots.has(slot.id) && slot.phase !== "revoked" && !slot.pausedByBackground && recordEpoch === slot.epoch) {
        void connectSlot(slot);
      }
    }, waitMs);
  }

  function scheduleSlotStatusRefresh(slot: HubSlot) {
    const t = slot.transport;
    if (!t || t.isClosed() || slot.pausedByBackground || slot.statusRefreshTimer !== null) return;
    const epoch = slot.epoch;
    slot.statusRefreshTimer = window.setTimeout(() => {
      slot.statusRefreshTimer = null;
      void refreshSlotHubStatus(slot, t, slotCallbacks(slot, t, epoch));
    }, STATUS_DEBOUNCE_MS);
  }

  function handleSlotEvent(slot: HubSlot, rawJson: string) {
    try {
      const parsed = JSON.parse(rawJson) as {
        seq?: number;
        type?: string;
        data?: { id?: string; device?: { id?: string; name?: string; level?: string } };
      };
      if (typeof parsed.seq === "number") {
        if (slot.lastSeq !== undefined && parsed.seq <= slot.lastSeq) return;
        slot.lastSeq = parsed.seq;
      }
      slot.sseRetryAttempt = 0;
      const eventDevice = parsed.data?.device;
      if (parsed.type === "device.revoked" && slot.record.deviceId && eventDevice?.id === slot.record.deviceId) {
        markSlotRevoked(slot, "该设备授权已在中心被吊销，请重新扫码配对");
        return;
      }
      if (parsed.type === "device.updated" && slot.record.deviceId && eventDevice?.id === slot.record.deviceId) {
        syncDeviceMeta(slot, eventDevice.name, eventDevice.level);
      }
      if ((parsed.type === "node.changed" && parsed.data?.id === "local") || (parsed.type && STATUS_REFRESH_EVENTS.has(parsed.type))) {
        scheduleSlotStatusRefresh(slot);
      }
    } catch {
      // pass raw JSON along even if shape inspection fails
    }

    if (slot.id === activeId) {
      eventListeners.forEach((cb) => {
        try {
          cb(rawJson);
        } catch {
          // ignore listener errors
        }
      });
    }
  }

  async function attachSlotEvents(slot: HubSlot, t: HubTransport, epoch: number, attempt: number): Promise<void> {
    if (epoch !== slot.epoch || slot.transport !== t || t.isClosed() || !slots.has(slot.id)) return;
    if (slot.sseRetryTimer !== null) {
      window.clearTimeout(slot.sseRetryTimer);
      slot.sseRetryTimer = null;
    }
    slot.sseHandle?.cancel();
    slot.sseHandle = null;

    const handleStreamFailure = (err: TransportError, fallbackMsg: string) => {
      if (epoch !== slot.epoch || !slots.has(slot.id) || slot.pausedByBackground) return;
      if (err.code === "unauthorized") {
        markSlotRevoked(slot, err.message);
        return;
      }
      if (!t.isClosed() && slot.transport === t && slot.sseRetryAttempt < SSE_RETRY_DELAYS_MS.length) {
        const delayMs = SSE_RETRY_DELAYS_MS[slot.sseRetryAttempt];
        slot.sseRetryAttempt += 1;
        const nextAttempt = slot.sseRetryAttempt;
        slot.sseRetryTimer = window.setTimeout(() => {
          slot.sseRetryTimer = null;
          void attachSlotEvents(slot, t, epoch, nextAttempt);
        }, delayMs);
        return;
      }
      setSlotState(slot, "offline", err.message || fallbackMsg, true);
      scheduleSlotReconnect(slot, epoch);
    };

    try {
      const seq = Math.max(slot.lastSeq ?? 0, slot.snapshotSeq ?? 0);
      const handle = await t.subscribeEvents(
        seq > 0 ? seq : undefined,
        (raw) => {
          if (epoch === slot.epoch && slots.has(slot.id)) handleSlotEvent(slot, raw);
        },
        (err) => handleStreamFailure(err, "实时连接已断开，正在重连…"),
      );
      if (epoch !== slot.epoch || slot.transport !== t || !slots.has(slot.id)) {
        handle.cancel();
        return;
      }
      slot.sseHandle = handle;
      if (attempt > 0 && slot.phase === "connected" && slot.id === activeId) emitStatus(true);
    } catch (err) {
      const te = err instanceof TransportError ? err : new TransportError("hub_offline", String(err));
      handleStreamFailure(te, "实时事件流连接失败，正在重连…");
    }
  }

  async function connectSlot(slot: HubSlot) {
    if (!slots.has(slot.id)) return;
    slot.pausedByBackground = false;
    const epoch = ++slot.epoch;
    setSlotState(
      slot,
      "connecting",
      slot.record.mode === "iroh" ? "正在经中继连接中心…" : `正在连接 ${slot.record.host}…`,
      true,
    );
    await teardownSlot(slot);
    if (epoch !== slot.epoch || !slots.has(slot.id)) return;

    try {
      const t = await connectTransport(slot.record, (stage) => {
        if (epoch === slot.epoch && slots.has(slot.id)) setSlotState(slot, "connecting", stage);
      });
      if (epoch !== slot.epoch || !slots.has(slot.id)) {
        await t.close();
        return;
      }

      slot.transport = t;
      slot.linkStatus = t.linkStatus;
      slot.connectedRelay = t.connectedRelay;
      slot.linkUnsub =
        t.onLinkStatusChange?.((status) => {
          if (epoch !== slot.epoch) return;
          slot.linkStatus = status;
          notifySnapshots();
          notifyConnectionState();
        }) ?? null;
      slot.closeUnsub =
        t.onClosed?.(() => {
          if (epoch !== slot.epoch || slot.transport !== t || slot.pausedByBackground) return;
          if (slot.sseRetryTimer !== null) {
            window.clearTimeout(slot.sseRetryTimer);
            slot.sseRetryTimer = null;
          }
          slot.sseHandle?.cancel();
          slot.sseHandle = null;
          if (slot.phase !== "revoked") {
            setSlotState(slot, "offline", "连接已断开，正在重连…", true);
            scheduleSlotReconnect(slot, epoch);
          }
        }) ?? null;

      if (slot.record.mode === "iroh" && t.connectedRelay && t.connectedRelay !== slot.record.relay) {
        persistSlotRecord(slot, { relay: t.connectedRelay });
      }

      slot.backoffIdx = 0;
      slot.sseRetryAttempt = 0;
      await attachSlotEvents(slot, t, epoch, 0);
      if (epoch !== slot.epoch || slot.transport !== t || !slots.has(slot.id)) return;
      setSlotState(slot, "connected", "", true);
      const cb = slotCallbacks(slot, t, epoch);
      void refreshSlotHubStatus(slot, t, cb);
      void refreshSlotPairingMeta(slot, t, cb);
    } catch (err) {
      if (epoch !== slot.epoch || !slots.has(slot.id)) return;
      const te = err instanceof TransportError ? err : new TransportError("hub_offline", String(err));
      if (te.code === "unauthorized") {
        markSlotRevoked(slot, te.message);
      } else {
        setSlotState(slot, "offline", te.message || "连接中心失败，正在重连…", true);
        scheduleSlotReconnect(slot, epoch);
      }
    }
  }

  async function pauseBackgroundSlots() {
    if (document.visibilityState !== "hidden") return;
    let changed = false;
    const tasks: Promise<void>[] = [];
    for (const slot of slots.values()) {
      if (slot.id === activeId || slot.phase === "revoked") continue;
      slot.pausedByBackground = true;
      slot.epoch += 1;
      tasks.push(teardownSlot(slot));
      slot.phase = "offline";
      slot.detail = "后台休眠中";
      changed = true;
    }
    await Promise.all(tasks);
    if (changed) {
      notifySnapshots();
      notifyConnectionState();
    }
  }

  async function wakeSlot(slot: HubSlot, forceProbe: boolean, sleptMs: number) {
    if (!slots.has(slot.id) || slot.phase === "revoked" || slot.wakeChecking) return;
    const cur = slot.transport;
    if (slot.pausedByBackground || !cur || cur.isClosed()) {
      if (slot.phase !== "connecting") {
        slot.backoffIdx = 0;
        await connectSlot(slot);
      }
      return;
    }
    const probeThresholdMs = platform === "android" ? 15_000 : 3000;
    if ((forceProbe || sleptMs >= probeThresholdMs) && cur.wakeCheck) {
      slot.wakeChecking = true;
      try {
        const result = await cur.wakeCheck();
        if (slot.transport !== cur || !slots.has(slot.id)) return;
        if (result === "dead") {
          slot.backoffIdx = 0;
          await connectSlot(slot);
          return;
        }
        if (!slot.sseHandle) void attachSlotEvents(slot, cur, slot.epoch, 0);
        void refreshSlotHubStatus(slot, cur, slotCallbacks(slot, cur, slot.epoch));
      } finally {
        slot.wakeChecking = false;
      }
    } else {
      if (!slot.sseHandle) void attachSlotEvents(slot, cur, slot.epoch, 0);
      if (cur.linkStatus && cur.linkStatus.kind !== "p2p") void cur.retryP2p?.();
    }
  }

  async function onWake(forceProbe: boolean) {
    if (document.visibilityState === "hidden") {
      hiddenAt = Date.now();
      if (backgroundPauseTimer === null) {
        backgroundPauseTimer = window.setTimeout(() => {
          backgroundPauseTimer = null;
          void pauseBackgroundSlots();
        }, BG_PAUSE_GRACE_MS);
      }
      return;
    }
    if (backgroundPauseTimer !== null) {
      window.clearTimeout(backgroundPauseTimer);
      backgroundPauseTimer = null;
    }
    if (platform === "web") void registerServiceWorker();
    if (platform === "android") {
      syncKeepAliveForActive(true);
      notifySnapshots();
    }
    const sleptMs = hiddenAt > 0 ? Date.now() - hiddenAt : 0;
    hiddenAt = 0;
    await Promise.all([...slots.values()].map((slot) => wakeSlot(slot, forceProbe, sleptMs)));
  }

  async function switchHost(hostId: string): Promise<void> {
    const target = slots.get(hostId);
    if (!target) throw new Error(`未知主机: ${hostId}`);
    activeId = hostId;
    store = setActiveHubId(store, hostId);
    saveHubStore(store);
    syncKeepAliveForActive(typeof document === "undefined" || document.visibilityState !== "hidden");
    notifySnapshots();
    notifyConnectionState(true);
    emitStatus(true);

    if (target.phase !== "revoked" && (!target.transport || target.transport.isClosed()) && target.phase !== "connecting") {
      target.backoffIdx = 0;
      void connectSlot(target);
    } else if (target.transport && !target.transport.isClosed()) {
      if (!target.sseHandle) void attachSlotEvents(target, target.transport, target.epoch, 0);
      void refreshSlotHubStatus(target, target.transport, slotCallbacks(target, target.transport, target.epoch));
    }
  }

  async function pairWithRecord(record: PairingRecord): Promise<void> {
    store = upsertHubRecord(store, record, true);
    saveHubStore(store);
    const id = store.activeId;
    const saved = store.hubs.find((h) => h.id === id);
    if (!saved) return;

    let slot = slots.get(id);
    if (slot) {
      slot.record = saved;
      slot.lastSeq = undefined;
      slot.snapshotSeq = undefined;
      slot.backoffIdx = 0;
    } else {
      slot = createSlot(saved);
      slots.set(id, slot);
    }
    activeId = id;
    syncKeepAliveForActive(typeof document === "undefined" || document.visibilityState !== "hidden");
    notifySnapshots();
    notifyConnectionState(true);
    emitStatus(true);
    await connectSlot(slot);
  }

  async function renameHost(hostId: string, alias: string): Promise<void> {
    const target = slots.get(hostId);
    if (!target) throw new Error(`未知主机: ${hostId}`);
    store = renameHubRecord(store, hostId, alias);
    saveHubStore(store);
    const updated = store.hubs.find((h) => h.id === hostId);
    if (updated) target.record = updated;
    if (hostId === activeId) syncKeepAliveForActive(false);
    notifySnapshots();
    notifyConnectionState(true);
  }

  async function reconnectHost(hostId: string): Promise<void> {
    const target = slots.get(hostId);
    if (!target) throw new Error(`未知主机: ${hostId}`);
    target.backoffIdx = 0;
    await connectSlot(target);
  }

  async function forgetHost(hostId: string): Promise<void> {
    const target = slots.get(hostId);
    if (!target) return;
    target.epoch += 1;
    await teardownSlot(target);
    slots.delete(hostId);
    store = removeHubRecord(store, hostId);
    saveHubStore(store);
    activeId = store.activeId;

    const nextActive = getActiveSlot();
    syncKeepAliveForActive(false);
    notifySnapshots();
    notifyConnectionState(true);
    emitStatus(true);
    if (
      nextActive &&
      nextActive.phase !== "revoked" &&
      (!nextActive.transport || nextActive.transport.isClosed()) &&
      nextActive.phase !== "connecting"
    ) {
      nextActive.backoffIdx = 0;
      void connectSlot(nextActive);
    }
  }

  async function reconnectNow(): Promise<void> {
    const active = getActiveSlot();
    if (!active) {
      notifySnapshots();
      notifyConnectionState(true);
      emitStatus(true);
      return;
    }
    await reconnectHost(active.id);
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
    switchHost,
    renameHost,
    reconnectHost,
    forgetHost,
    reconnectNow,
    async retryP2p() {
      await getActiveSlot()?.transport?.retryP2p?.();
    },
    async pingP2p() {
      return (await getActiveSlot()?.transport?.pingP2p?.()) ?? null;
    },
    runRelayDiagnostics: (preferredRelay) =>
      runRelayDiagnostics(preferredRelay ?? getActiveSlot()?.record.relay),
    getPushSupport,
    getCurrentPushEndpoint,
    async enableWebPush() {
      const t = getActiveSlot()?.transport;
      if (!t) throw new Error("尚未连接中心");
      return enableWebPush(t);
    },
    async disableWebPush() {
      await disableWebPush(getActiveSlot()?.transport ?? null);
    },
    async sendTestPush(endpoint) {
      const t = getActiveSlot()?.transport;
      if (!t) throw new Error("尚未连接中心");
      return sendTestPush(t, endpoint);
    },
    forceRefreshPwa,
    ...(platform === "android"
      ? {
          getKeepAliveConfig: getAndroidKeepAliveConfig,
          setKeepAliveEnabled(enabled: boolean) {
            setKeepAlivePreference(enabled);
            syncKeepAliveForActive(true);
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
      async switchHost(hostId) {
        await switchHost(hostId);
        return buildConnectionState();
      },
      async renameHost(hostId, alias) {
        await renameHost(hostId, alias);
        return buildConnectionState();
      },
      async reconnectHost(hostId) {
        await reconnectHost(hostId);
        return buildConnectionState();
      },
      async forgetHost(hostId) {
        await forgetHost(hostId);
        return buildConnectionState();
      },
      async reconnect() {
        await reconnectNow();
        return buildConnectionState();
      },
      async forget() {
        if (activeId) await forgetHost(activeId);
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
      const slot = getActiveSlot();
      const cur = slot?.transport;
      if (!slot || !cur || cur.isClosed()) {
        if (slot && slot.phase !== "revoked" && slot.phase !== "connecting") void connectSlot(slot);
        throw new Error(slot?.detail || "尚未连接到中心");
      }
      const reqEpoch = slot.epoch;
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
          captureSnapshotSeq(slot, res.body);
        }
        const cleanPath = path.split("?")[0];
        if (res.status >= 200 && res.status < 300 && (cleanPath === "/v1/info" || cleanPath === "/v1/hub/name")) {
          if (applySlotInfoBody(slot, res.body, (patch) => persistSlotRecord(slot, patch))) {
            notifySnapshots();
            notifyConnectionState();
          }
        }
        return res;
      } catch (err) {
        const te = err instanceof TransportError ? err : new TransportError("transport", String(err));
        if (te.code === "unauthorized") {
          markSlotRevoked(slot, te.message);
        } else if (cur.isClosed() && slots.has(slot.id) && slot.phase !== "revoked" && !slot.pausedByBackground) {
          setSlotState(slot, "offline", te.message || "连接已断开，正在重连…", true);
          scheduleSlotReconnect(slot, reqEpoch);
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
      for (const slot of slots.values()) {
        if (slot.phase !== "revoked" && !slot.transport && slot.phase !== "connecting") {
          void connectSlot(slot);
        }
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
  if (slots.size > 0) {
    for (const slot of slots.values()) {
      void connectSlot(slot);
    }
  }
  return bridge;
}
