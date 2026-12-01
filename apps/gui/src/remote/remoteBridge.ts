import type { ConnectionState, CrossAgentsBridge, HubResponse, PairStep, RemoteClientBridge, RemoteClientSnapshot } from "../bridge";
import type { HostSummary } from "../hostTypes";
import { getAndroidKeepAliveConfig, requestAndroidIgnoreBatteryOptimizations, setKeepAlivePreference, syncAndroidKeepAlive } from "./androidKeepAlive.ts";
import { createAndroidUpdatesBridge } from "./androidUpdater.ts";
import { applySlotInfoBody, captureSnapshotSeq, clearSlotTimers, createSlot, refreshSlotHubStatus, slotToHostSummary, STATUS_REFRESH_EVENTS, teardownSlot, toTunnelState, type HubSlot, type SlotSyncCallbacks } from "./hubSlot.ts";
import { disableWebPush, enableWebPush, forceRefreshPwa, getCurrentPushEndpoint, getPushSupport, sendTestPush } from "./push.ts";
import { applyRemoteTheme, attachSlotEvents, bindBrowserLifecycle, connectSlot, scheduleSlotReconnect, scheduleSlotStatusRefresh, type SlotLifecycleHost } from "./slotLifecycle.ts";
import { appendRevokedNotice, buildRemoteConnectionState, buildRemoteSnapshot, isUnauthorizedError, slotStatusString, transitionSlot, type SlotEvent } from "./slotMachine.ts";
import { cleanHostName, loadHubStore, removeHubRecord, renameHubRecord, saveHubStore, setActiveHubId, upsertHubRecord } from "./storage.ts";
import type { HttpMethod, HubTransport, RelayDiagItem } from "./transport/index.ts";
import type { HubStore, PairingRecord } from "./types.ts";

let transportModPromise: Promise<typeof import("./transport/index.ts")> | null = null;
const loadTransportMod = () => (transportModPromise ??= import("./transport/index.ts"));

export interface RemoteBridgeDeps {
  connectTransport?: (record: PairingRecord, onStage?: (detail: string) => void) => Promise<HubTransport>;
  redeemInvite?: (code: string, deviceName: string) => Promise<PairingRecord>;
  runRelayDiagnostics?: (preferredRelay?: string | null) => Promise<RelayDiagItem[]>;
  autoConnect?: boolean;
}

function defaultDeviceName(platform: "android" | "web"): string {
  if (platform === "android") return "我的 Android";
  const ua = typeof navigator !== "undefined" ? navigator.userAgent || "" : "";
  if (/iPhone|iPad|iPod/i.test(ua)) return "我的 iPhone";
  if (/Android/i.test(ua)) return "我的 Android";
  return "我的浏览器";
}

function errorMessage(err: unknown, fallback = "连接已断开"): string {
  return err instanceof Error && err.message ? err.message : fallback;
}

function isPageVisible(): boolean {
  return typeof document === "undefined" || document.visibilityState !== "hidden";
}

export function createRemoteBridge(platform: "android" | "web", deps: RemoteBridgeDeps = {}): CrossAgentsBridge {
  const connectImpl =
    deps.connectTransport ??
    (async (record, onStage) => (await loadTransportMod()).connectTransport(record, onStage));
  const redeemImpl =
    deps.redeemInvite ??
    (async (code, deviceName) => (await loadTransportMod()).redeemInviteWasm(code, deviceName));
  const diagImpl =
    deps.runRelayDiagnostics ??
    (async (preferredRelay) => (await loadTransportMod()).runRelayDiagnostics(preferredRelay));

  let store: HubStore = loadHubStore();
  const slots = new Map<string, HubSlot>();
  for (const rec of store.hubs) {
    const slot = createSlot(rec);
    slots.set(slot.id, slot);
  }
  let activeId = store.activeId && slots.has(store.activeId) ? store.activeId : (store.hubs[0]?.id ?? "");
  let revokedNotice: string | undefined;
  let eventsStarted = false;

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

  const buildSnapshot = (): RemoteClientSnapshot =>
    buildRemoteSnapshot({ platform, active: getActiveSlot(), hosts: buildHosts(), revokedNotice });

  const buildConnectionState = (): ConnectionState => {
    const active = getActiveSlot();
    return buildRemoteConnectionState({
      active,
      hosts: buildHosts(),
      defaultDeviceName: devNameDefault,
      tunnel: active ? toTunnelState(active.phase, active.detail, active.record, active.linkStatus) : undefined,
      revokedNotice,
    });
  };

  function notifySnapshots() {
    const snap = buildSnapshot();
    snapshotListeners.forEach((cb) => { try { cb(snap); } catch { /* ignore */ } });
  }

  function notifyConnectionState(force = false) {
    const state = buildConnectionState();
    const key = JSON.stringify(state);
    if (!force && key === lastConnectionJson) return;
    lastConnectionJson = key;
    connectionListeners.forEach((cb) => { try { cb(state); } catch { /* ignore */ } });
  }

  function emitStatus(force = false) {
    const next = slotStatusString(getActiveSlot());
    if (!force && next === lastStatusEmitted) return;
    lastStatusEmitted = next;
    statusListeners.forEach((cb) => { try { cb(next); } catch { /* ignore */ } });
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

  function applySlotEvent(slot: HubSlot, event: SlotEvent, forceStatus = false) {
    const next = transitionSlot({ phase: slot.phase, detail: slot.detail }, event);
    slot.phase = next.phase;
    slot.detail = next.detail;
    if (slot.id === activeId) syncKeepAliveForActive(isPageVisible());
    notifySnapshots();
    notifyConnectionState();
    if (slot.id === activeId) emitStatus(forceStatus);
  }

  function persistSlotRecord(slot: HubSlot, patch: Partial<PairingRecord>) {
    slot.record = { ...slot.record, ...patch, id: slot.id };
    store = upsertHubRecord(store, slot.record, false);
    saveHubStore(store);
    const saved = store.hubs.find((h) => h.id === slot.id);
    if (saved) slot.record = saved;
    if (slot.id === activeId) syncKeepAliveForActive(false);
    notifySnapshots();
    notifyConnectionState();
  }

  function syncDeviceMeta(slot: HubSlot, nextName?: string, nextLevel?: PairingRecord["level"]) {
    const effectiveName = nextName?.trim() || slot.record.deviceName;
    const effectiveLevel = nextLevel || slot.record.level;
    if (effectiveName === slot.record.deviceName && effectiveLevel === slot.record.level) return;
    persistSlotRecord(slot, { deviceName: effectiveName, ...(effectiveLevel ? { level: effectiveLevel } : {}) });
  }

  function slotCallbacks(slot: HubSlot, t: HubTransport, epoch: number): SlotSyncCallbacks {
    return {
      isCurrent: () => epoch === slot.epoch && slot.transport === t && slots.has(slot.id) && slot.phase !== "revoked",
      persist: (patch) => persistSlotRecord(slot, patch),
      onChange: () => { notifySnapshots(); notifyConnectionState(); },
      onUnauthorized: (reason) => { if (epoch === slot.epoch && slots.has(slot.id)) handleSlotRevoked(slot, reason); },
    };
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
        handleSlotRevoked(slot, "该设备授权已被主机吊销，请重新扫码配对");
        return;
      }
      if (parsed.type === "device.updated" && slot.record.deviceId && eventDevice?.id === slot.record.deviceId) {
        syncDeviceMeta(slot, eventDevice.name, eventDevice.level);
      }
      if ((parsed.type === "node.changed" && parsed.data?.id === "local") || (parsed.type && STATUS_REFRESH_EVENTS.has(parsed.type))) {
        scheduleSlotStatusRefresh(lifecycleHost, slot);
      }
    } catch {
      // pass raw JSON along even if shape inspection fails
    }
    if (slot.id === activeId) {
      eventListeners.forEach((cb) => { try { cb(rawJson); } catch { /* ignore */ } });
    }
  }

  const lifecycleHost: SlotLifecycleHost = {
    platform,
    slots,
    getActiveId: () => activeId,
    connectTransport: connectImpl,
    applyEvent: applySlotEvent,
    persistRecord: persistSlotRecord,
    onRevoked: (slot, reason) => handleSlotRevoked(slot, reason),
    onRawEvent: handleSlotEvent,
    onVisualChange: () => { notifySnapshots(); notifyConnectionState(); },
    emitActiveStatus: (force) => emitStatus(force),
    callbacksFor: slotCallbacks,
  };

  function ensureActiveConnected() {
    const nextActive = getActiveSlot();
    if (
      nextActive &&
      nextActive.phase !== "revoked" &&
      (!nextActive.transport || nextActive.transport.isClosed()) &&
      nextActive.phase !== "connecting"
    ) {
      nextActive.backoffIdx = 0;
      void connectSlot(lifecycleHost, nextActive);
    }
  }

  function handleSlotRevoked(slot: HubSlot, reason: string) {
    if (!slots.has(slot.id)) return;
    const next = transitionSlot({ phase: slot.phase, detail: slot.detail }, { type: "revoked", detail: reason });
    slot.phase = next.phase;
    slot.detail = next.detail;
    slot.epoch += 1;
    clearSlotTimers(slot);
    slot.sseHandle?.cancel();
    slot.sseHandle = null;
    void teardownSlot(slot).catch(() => {});

    const hostDisplayName = cleanHostName(slot.record.host, slot.record.alias) || slot.record.host;
    slots.delete(slot.id);
    store = removeHubRecord(store, slot.id);
    saveHubStore(store);
    activeId = store.activeId;
    revokedNotice = appendRevokedNotice(revokedNotice, hostDisplayName);

    syncKeepAliveForActive(false);
    notifySnapshots();
    notifyConnectionState(true);
    emitStatus(true);
    ensureActiveConnected();
  }

  function dismissRevokedNotice() {
    if (!revokedNotice) return;
    revokedNotice = undefined;
    notifySnapshots();
    notifyConnectionState(true);
  }

  async function switchHost(hostId: string): Promise<void> {
    const target = slots.get(hostId);
    if (!target) throw new Error(`未知主机: ${hostId}`);
    activeId = hostId;
    store = setActiveHubId(store, hostId);
    saveHubStore(store);
    syncKeepAliveForActive(isPageVisible());
    notifySnapshots();
    notifyConnectionState(true);
    emitStatus(true);
    if (target.phase !== "revoked" && (!target.transport || target.transport.isClosed()) && target.phase !== "connecting") {
      target.backoffIdx = 0;
      void connectSlot(lifecycleHost, target);
    } else if (target.transport && !target.transport.isClosed()) {
      if (!target.sseHandle) void attachSlotEvents(lifecycleHost, target, target.transport, target.epoch, 0);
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
    syncKeepAliveForActive(isPageVisible());
    notifySnapshots();
    notifyConnectionState(true);
    emitStatus(true);
    await connectSlot(lifecycleHost, slot);
  }

  async function renameHost(hostId: string, alias: string): Promise<void> {
    const target = slots.get(hostId);
    if (!target) throw new Error(`未知主机: ${hostId}`);
    const trimmed = alias.trim();
    const cur = target.transport;
    if (cur && !cur.isClosed() && target.phase === "connected") {
      try {
        const res = await cur.request("POST", "/v1/hub/name", { name: trimmed });
        if (res.status === 401) { handleSlotRevoked(target, "设备授权已失效或已被主机吊销"); return; }
        if (res.status >= 200 && res.status < 300) {
          applySlotInfoBody(target, res.body, (patch) => persistSlotRecord(target, patch), { clearAlias: true });
          notifySnapshots();
          notifyConnectionState(true);
          return;
        }
      } catch (err) {
        if (isUnauthorizedError(err)) { handleSlotRevoked(target, errorMessage(err, "设备授权已被主机吊销")); return; }
      }
    }
    const localAlias = trimmed && trimmed !== cleanHostName(target.record.host) ? trimmed : "";
    store = renameHubRecord(store, hostId, localAlias);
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
    await connectSlot(lifecycleHost, target);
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
    syncKeepAliveForActive(false);
    notifySnapshots();
    notifyConnectionState(true);
    emitStatus(true);
    ensureActiveConnected();
  }

  async function reconnectNow(): Promise<void> {
    const active = getActiveSlot();
    if (!active) { notifySnapshots(); notifyConnectionState(true); emitStatus(true); return; }
    await reconnectHost(active.id);
  }

  bindBrowserLifecycle(lifecycleHost, () => {
    syncKeepAliveForActive(true);
    notifySnapshots();
  });

  const remoteClient: RemoteClientBridge = {
    platform,
    getSnapshot: buildSnapshot,
    onSnapshot(listener) { snapshotListeners.add(listener); return () => snapshotListeners.delete(listener); },
    pairWithRecord,
    switchHost,
    renameHost,
    reconnectHost,
    forgetHost,
    dismissRevokedNotice,
    reconnectNow,
    async retryP2p() { await getActiveSlot()?.transport?.retryP2p?.(); },
    async pingP2p() { return (await getActiveSlot()?.transport?.pingP2p?.()) ?? null; },
    runRelayDiagnostics: (preferredRelay) => diagImpl(preferredRelay ?? getActiveSlot()?.record.relay),
    getPushSupport,
    getCurrentPushEndpoint,
    async enableWebPush() { const t = getActiveSlot()?.transport; if (!t) throw new Error("尚未连接主机"); return enableWebPush(t); },
    async disableWebPush() { await disableWebPush(getActiveSlot()?.transport ?? null); },
    async sendTestPush(endpoint) { const t = getActiveSlot()?.transport; if (!t) throw new Error("尚未连接主机"); return sendTestPush(t, endpoint); },
    forceRefreshPwa,
    ...(platform === "android"
      ? {
          getKeepAliveConfig: getAndroidKeepAliveConfig,
          setKeepAliveEnabled(enabled: boolean) { setKeepAlivePreference(enabled); syncKeepAliveForActive(true); notifySnapshots(); },
          requestIgnoreBatteryOptimizations: requestAndroidIgnoreBatteryOptimizations,
        }
      : {}),
  };

  const bridge: CrossAgentsBridge = {
    connection: {
      get: async () => buildConnectionState(),
      async pairCode(code, deviceName) {
        const emitStep = (step: PairStep) => pairListeners.forEach((cb) => cb(step));
        emitStep("redeem");
        const record = await redeemImpl(code.trim(), deviceName.trim() || devNameDefault);
        emitStep("forward");
        await pairWithRecord(record);
        emitStep("check");
        return buildConnectionState();
      },
      async use(mode) {
        if (mode === "local") throw new Error("移动端 / 网页端不包含本机 Hub，只能连接远程主机");
        await reconnectNow();
        return buildConnectionState();
      },
      switchHost: async (hostId) => { await switchHost(hostId); return buildConnectionState(); },
      renameHost: async (hostId, alias) => { await renameHost(hostId, alias); return buildConnectionState(); },
      reconnectHost: async (hostId) => { await reconnectHost(hostId); return buildConnectionState(); },
      forgetHost: async (hostId) => { await forgetHost(hostId); return buildConnectionState(); },
      dismissRevokedNotice: async () => { dismissRevokedNotice(); return buildConnectionState(); },
      reconnect: async () => { await reconnectNow(); return buildConnectionState(); },
      forget: async () => { if (activeId) await forgetHost(activeId); return buildConnectionState(); },
      onState(listener) { connectionListeners.add(listener); return () => connectionListeners.delete(listener); },
      onPairStep(listener) { pairListeners.add(listener); return () => pairListeners.delete(listener); },
    },
    async request(method, path, body): Promise<HubResponse> {
      const slot = getActiveSlot();
      const cur = slot?.transport;
      if (!slot || !cur || cur.isClosed()) {
        if (slot && slot.phase !== "revoked" && slot.phase !== "connecting") void connectSlot(lifecycleHost, slot);
        throw new Error(slot?.detail || "尚未连接到主机");
      }
      const reqEpoch = slot.epoch;
      let parsed: unknown = undefined;
      if (body !== null) {
        try { parsed = JSON.parse(body); } catch { parsed = body; }
      }
      try {
        const res = await cur.request(method as HttpMethod, path, parsed);
        if (res.status === 401) {
          handleSlotRevoked(slot, "设备授权已失效或已被主机吊销");
          throw new Error("设备授权已失效或已被主机吊销");
        }
        if (method === "GET" && res.status >= 200 && res.status < 300) captureSnapshotSeq(slot, res.body);
        const cleanPath = path.split("?")[0];
        if (res.status >= 200 && res.status < 300 && (cleanPath === "/v1/info" || cleanPath === "/v1/hub/name")) {
          if (applySlotInfoBody(slot, res.body, (patch) => persistSlotRecord(slot, patch), { clearAlias: method === "POST" && cleanPath === "/v1/hub/name" })) {
            notifySnapshots();
            notifyConnectionState();
          }
        }
        return res;
      } catch (err) {
        const msg = errorMessage(err);
        if (isUnauthorizedError(err)) {
          handleSlotRevoked(slot, msg);
        } else if (cur.isClosed() && slots.has(slot.id) && slot.phase !== "revoked" && !slot.pausedByBackground) {
          applySlotEvent(slot, { type: "offline", detail: msg || "连接已断开，正在重连…" }, true);
          scheduleSlotReconnect(lifecycleHost, slot, reqEpoch);
        }
        const status = err && typeof err === "object" && "status" in err ? Number((err as { status?: unknown }).status) : 0;
        if (method === "POST" && !isUnauthorizedError(err) && !status) {
          return { status: 0, body: JSON.stringify({ error: { code: "outcome_unknown", message: msg || "请求未收到主机回复，消息可能已经送达" } }) };
        }
        throw new Error(msg);
      }
    },
    startEvents() {
      eventsStarted = true;
      emitStatus(true);
      for (const slot of slots.values()) {
        if (slot.phase !== "revoked" && !slot.transport && slot.phase !== "connecting") void connectSlot(lifecycleHost, slot);
      }
    },
    onEvent(listener) { eventListeners.add(listener); return () => eventListeners.delete(listener); },
    onStatus(listener) {
      statusListeners.add(listener);
      if (eventsStarted) { try { listener(slotStatusString(getActiveSlot())); } catch { /* ignore */ } }
      return () => statusListeners.delete(listener);
    },
    async writeClipboard(text) {
      if (navigator.clipboard?.writeText) { await navigator.clipboard.writeText(text); return; }
      throw new Error("当前环境不支持剪贴板写入");
    },
    setTheme: ({ dark, background }) => applyRemoteTheme(dark, background),
    remoteClient,
    updates: platform === "android" ? createAndroidUpdatesBridge() : undefined,
  };

  if (deps.autoConnect !== false && slots.size > 0) {
    for (const slot of slots.values()) void connectSlot(lifecycleHost, slot);
  }
  return bridge;
}

export function installRemoteBridge(platform: "android" | "web"): CrossAgentsBridge {
  if (window.crossagents) return window.crossagents;
  const bridge = createRemoteBridge(platform);
  window.crossagents = bridge;
  return bridge;
}
