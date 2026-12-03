import { registerServiceWorker } from "./push.ts";
import {
  applySlotInfoBody,
  cancelSlotEvents,
  clearSlotTimers,
  refreshSlotHubStatus,
  refreshSlotPairingMeta,
  teardownSlot,
  type HubSlot,
  type SlotSyncCallbacks,
} from "./hubSlot.ts";
import { isCancelledError, isUnauthorizedError, transitionSlot, type SlotEvent } from "./slotMachine.ts";
import { TransportError } from "./transportContract.ts";
import type { HubTransport } from "./transport/index.ts";
import type { PairingRecord } from "./types.ts";

const BACKOFF_MS = [1500, 3000, 5000, 10_000];
const PROBE_TIMEOUT_MS = 6000;
const STABLE_CONNECTION_MS = 30_000;
const BG_PAUSE_GRACE_MS = 15_000;
const STATUS_DEBOUNCE_MS = 250;

export interface SlotLifecycleHost {
  platform: "android" | "web";
  slots: ReadonlyMap<string, HubSlot>;
  getActiveId: () => string;
  getClientName: () => string;
  connectTransport: (record: PairingRecord, onStage?: (detail: string) => void) => Promise<HubTransport>;
  applyEvent: (slot: HubSlot, event: SlotEvent, forceStatus?: boolean) => void;
  persistRecord: (slot: HubSlot, patch: Partial<PairingRecord>) => void;
  onRevoked: (slot: HubSlot, reason: string) => void;
  onRawEvent: (slot: HubSlot, rawJson: string) => void;
  onVisualChange: () => void;
  callbacksFor: (slot: HubSlot, t: HubTransport, epoch: number) => SlotSyncCallbacks;
}

function errorMessage(err: unknown, fallback = "连接已断开"): string {
  return err instanceof Error && err.message ? err.message : fallback;
}

/** Reads `slot.phase` across `await` boundaries without stale TS narrowing. */
function isSlotRevoked(slot: HubSlot): boolean {
  return slot.phase === "revoked";
}

function isCurrent(host: SlotLifecycleHost, slot: HubSlot, epoch: number): boolean {
  return host.slots.get(slot.id) === slot && slot.epoch === epoch && !isSlotRevoked(slot) && !slot.pausedByBackground;
}

function scheduleSlotReconnect(host: SlotLifecycleHost, slot: HubSlot, epoch: number): void {
  if (!isCurrent(host, slot, epoch) || slot.reconnectTimer !== null) return;
  const waitMs = BACKOFF_MS[Math.min(slot.backoffIdx, BACKOFF_MS.length - 1)];
  slot.backoffIdx = Math.min(slot.backoffIdx + 1, BACKOFF_MS.length - 1);
  slot.reconnectTimer = globalThis.setTimeout(() => {
    slot.reconnectTimer = null;
    if (isCurrent(host, slot, epoch)) void connectSlot(host, slot);
  }, waitMs);
}

export function reportSlotFailure(host: SlotLifecycleHost, slot: HubSlot, epoch: number, err: unknown): void {
  if (!isCurrent(host, slot, epoch)) return;
  if (isUnauthorizedError(err)) {
    host.onRevoked(slot, errorMessage(err, "客户端授权已被 Hub 吊销"));
    return;
  }
  if (slot.phase === "offline" && slot.reconnectTimer !== null) return;
  if (slot.connectedSince !== undefined && Date.now() - slot.connectedSince >= STABLE_CONNECTION_MS) slot.backoffIdx = 0;
  slot.connectedSince = undefined;
  cancelSlotEvents(slot);
  host.applyEvent(slot, { type: "offline", detail: errorMessage(err, "连接已断开，正在重连…") }, true);
  scheduleSlotReconnect(host, slot, epoch);
}

export function scheduleSlotStatusRefresh(host: SlotLifecycleHost, slot: HubSlot): void {
  const t = slot.transport;
  if (!t || t.isClosed() || slot.pausedByBackground || slot.statusRefreshTimer !== null) return;
  const epoch = slot.epoch;
  slot.statusRefreshTimer = globalThis.setTimeout(() => {
    slot.statusRefreshTimer = null;
    void refreshSlotHubStatus(slot, t, host.callbacksFor(slot, t, epoch));
  }, STATUS_DEBOUNCE_MS);
}

async function bounded<T>(operation: Promise<T>, onTimeout?: () => void): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    return await Promise.race([
      operation,
      new Promise<never>((_, reject) => {
        timer = globalThis.setTimeout(() => {
          onTimeout?.();
          reject(new TransportError("transport", "连接验证超时"));
        }, PROBE_TIMEOUT_MS);
      }),
    ]);
  } finally {
    globalThis.clearTimeout(timer);
  }
}

async function attachSlotEvents(host: SlotLifecycleHost, slot: HubSlot, t: HubTransport, epoch: number): Promise<boolean> {
  cancelSlotEvents(slot);
  const streamEpoch = slot.streamEpoch;
  const current = () => isCurrent(host, slot, epoch) && slot.transport === t && streamEpoch === slot.streamEpoch;
  const subscription = t.subscribeEvents(
    slot.lastSeq,
    (raw) => { if (current()) host.onRawEvent(slot, raw); },
    (err) => { if (current()) reportSlotFailure(host, slot, epoch, err); },
  ).then(handle => {
    if (!current()) {
      handle.cancel();
      return null;
    }
    return handle;
  });
  const handle = await bounded(subscription, () => { if (current()) cancelSlotEvents(slot); });
  if (!handle || !current() || t.isClosed()) {
    handle?.cancel();
    return false;
  }
  slot.sseHandle = handle;
  return true;
}

// Verify HTTP and recreate the event stream even when QUIC still reports open.
async function verifySlot(host: SlotLifecycleHost, slot: HubSlot, t: HubTransport, epoch: number): Promise<boolean> {
  const info = await bounded(t.request("GET", "/v1/info"));
  if (!isCurrent(host, slot, epoch) || slot.transport !== t) return false;
  if (info.status === 401) throw new TransportError("unauthorized", "客户端授权已失效或已被 Hub 吊销", 401);
  if (info.status !== 200 || t.isClosed()) throw new TransportError("hub_offline", "无法验证 Hub 连接");
  if (!await attachSlotEvents(host, slot, t, epoch) || !isCurrent(host, slot, epoch)) return false;
  const changed = applySlotInfoBody(slot, info.body, patch => host.persistRecord(slot, patch));
  if (changed) host.onVisualChange();
  return true;
}

function publishConnected(host: SlotLifecycleHost, slot: HubSlot, t: HubTransport, epoch: number): boolean {
  if (!isCurrent(host, slot, epoch) || slot.transport !== t || t.isClosed() || !slot.sseHandle) return false;
  if (slot.reconnectTimer !== null) {
    globalThis.clearTimeout(slot.reconnectTimer);
    slot.reconnectTimer = null;
  }
  slot.connectedSince = Date.now();
  host.applyEvent(slot, { type: "connected" }, true);
  return true;
}

async function dialSlot(host: SlotLifecycleHost, slot: HubSlot): Promise<void> {
  if (host.slots.get(slot.id) !== slot || isSlotRevoked(slot)) return;
  slot.pausedByBackground = false;
  const epoch = ++slot.epoch;
  host.applyEvent(
    slot,
    {
      type: "dial_start",
      detail: slot.record.mode === "iroh" ? "正在经中继连接 Hub…" : `正在连接 ${slot.record.host}…`,
    },
    true,
  );
  await teardownSlot(slot);
  if (!isCurrent(host, slot, epoch)) return;
  try {
    const t = await host.connectTransport(slot.record, (stage) => {
      if (isCurrent(host, slot, epoch)) host.applyEvent(slot, { type: "dial_stage", detail: stage });
    });
    if (!isCurrent(host, slot, epoch)) {
      await t.close().catch(() => {});
      return;
    }
    slot.transport = t;
    slot.linkStatus = t.linkStatus;
    slot.connectedRelay = t.connectedRelay;
    slot.linkUnsub = t.onLinkStatusChange?.((status) => {
      if (!isCurrent(host, slot, epoch)) return;
      slot.linkStatus = status;
      host.onVisualChange();
    }) ?? null;
    slot.closeUnsub = t.onClosed?.(() => {
      reportSlotFailure(host, slot, epoch, new Error("连接已断开，正在重连…"));
    }) ?? null;
    if (slot.record.mode === "iroh" && t.connectedRelay && t.connectedRelay !== slot.record.relay) {
      host.persistRecord(slot, { relay: t.connectedRelay });
    }
    if (!await verifySlot(host, slot, t, epoch) || !publishConnected(host, slot, t, epoch)) {
      if (isCurrent(host, slot, epoch)) {
        reportSlotFailure(host, slot, epoch, new Error("实时连接已断开，正在重连…"));
      }
      return;
    }
    if (!isCurrent(host, slot, epoch)) return;
    void refreshSlotPairingMeta(slot, t, host.callbacksFor(slot, t, epoch), host.getClientName());
  } catch (err) {
    if (!isCancelledError(err)) reportSlotFailure(host, slot, epoch, err);
  }
}

function recoverOnce(slot: HubSlot, operation: () => Promise<void>): Promise<void> {
  if (slot.recovery) return slot.recovery;
  const recovery = Promise.resolve().then(() => {
    if (slot.recovery === recovery) return operation();
  }).finally(() => {
    if (slot.recovery === recovery) slot.recovery = null;
  });
  slot.recovery = recovery;
  return recovery;
}

export function connectSlot(host: SlotLifecycleHost, slot: HubSlot): Promise<void> {
  if (host.slots.get(slot.id) !== slot || isSlotRevoked(slot)) return Promise.resolve();
  return recoverOnce(slot, () => dialSlot(host, slot));
}

export async function readySlot(host: SlotLifecycleHost, slot: HubSlot): Promise<HubTransport | null> {
  if (slot.recovery) await slot.recovery;
  else if ((!slot.transport || slot.transport.isClosed()) && slot.reconnectTimer === null) await connectSlot(host, slot);
  const t = slot.transport;
  return host.slots.get(slot.id) === slot && !slot.pausedByBackground &&
    slot.phase === "connected" && slot.sseHandle && t && !t.isClosed() ? t : null;
}

export async function pauseBackgroundSlots(host: SlotLifecycleHost): Promise<void> {
  if (typeof document !== "undefined" && document.visibilityState !== "hidden") return;
  const activeId = host.getActiveId();
  let changed = false;
  const tasks: Promise<void>[] = [];
  for (const slot of host.slots.values()) {
    if (slot.id === activeId || isSlotRevoked(slot) || slot.pausedByBackground) continue;
    slot.pausedByBackground = true;
    slot.epoch += 1;
    slot.recovery = null;
    tasks.push(teardownSlot(slot));
    const next = transitionSlot({ phase: slot.phase, detail: slot.detail }, { type: "bg_pause" });
    slot.phase = next.phase;
    slot.detail = next.detail;
    changed = true;
  }
  await Promise.all(tasks);
  if (changed) host.onVisualChange();
}

export function wakeSlot(host: SlotLifecycleHost, slot: HubSlot): Promise<void> {
  if (host.slots.get(slot.id) !== slot || isSlotRevoked(slot)) return Promise.resolve();
  return recoverOnce(slot, async () => {
    const cur = slot.transport;
    const epoch = slot.epoch;
    if (slot.pausedByBackground || !cur || cur.isClosed() || slot.phase === "offline") {
      await dialSlot(host, slot);
      return;
    }
    clearSlotTimers(slot);
    cancelSlotEvents(slot);
    host.applyEvent(slot, { type: "dial_start", detail: "正在验证 Hub 连接…" });
    try {
      if (await verifySlot(host, slot, cur, epoch) && publishConnected(host, slot, cur, epoch)) return;
    } catch (err) {
      if (isUnauthorizedError(err)) {
        reportSlotFailure(host, slot, epoch, err);
        return;
      }
    }
    if (isCurrent(host, slot, epoch)) await dialSlot(host, slot);
  });
}

/** Binds page wake/sleep listeners; the returned disposer removes every one of them. */
export function bindBrowserLifecycle(host: SlotLifecycleHost, onAndroidWake: () => void): () => void {
  let backgroundPauseTimer: ReturnType<typeof setTimeout> | null = null;
  let lastWakeAt = -Infinity;
  const onWake = async (supplemental = false) => {
    if (typeof document !== "undefined" && document.visibilityState === "hidden") {
      lastWakeAt = -Infinity;
      if (backgroundPauseTimer === null) {
        backgroundPauseTimer = globalThis.setTimeout(() => {
          backgroundPauseTimer = null;
          void pauseBackgroundSlots(host);
        }, BG_PAUSE_GRACE_MS);
      }
      return;
    }
    if (backgroundPauseTimer !== null) {
      globalThis.clearTimeout(backgroundPauseTimer);
      backgroundPauseTimer = null;
    }
    if (supplemental && Date.now() - lastWakeAt < STATUS_DEBOUNCE_MS) return;
    lastWakeAt = Date.now();
    if (host.platform === "web") void registerServiceWorker();
    const recovering = [...host.slots.values()].map((slot) => wakeSlot(host, slot));
    if (host.platform === "android") onAndroidWake();
    await Promise.all(recovering);
  };

  const disposers: Array<() => void> = [];
  const listen = <T extends EventTarget>(target: T, type: string, handler: (ev: Event) => void) => {
    target.addEventListener(type, handler);
    disposers.push(() => target.removeEventListener(type, handler));
  };
  if (typeof document !== "undefined") listen(document, "visibilitychange", () => { void onWake(); });
  if (typeof window !== "undefined") {
    listen(window, "pageshow", () => { void onWake(true); });
    listen(window, "online", () => { void onWake(); });
    listen(window, "offline", () => { void onWake(); });
    if (host.platform === "android") listen(window, "focus", () => { void onWake(true); });
    if (host.platform === "web") {
      void registerServiceWorker();
      const sw = navigator.serviceWorker;
      if (sw) {
        listen(sw, "message", (ev) => {
          const msg = (ev as MessageEvent).data as { type?: string; question_id?: string; agent_id?: string; hash?: string } | undefined;
          if (msg?.type !== "OPEN_QUESTION") return;
          window.location.hash = msg.hash
            ? msg.hash.replace(/^#/, "")
            : msg.agent_id && msg.question_id
              ? `/s/${encodeURIComponent(msg.agent_id)}/questions/${encodeURIComponent(msg.question_id)}`
              : msg.agent_id
                ? `/s/${encodeURIComponent(msg.agent_id)}`
                : window.location.hash;
        });
      }
    }
  }
  return () => {
    for (const dispose of disposers.splice(0)) dispose();
    if (backgroundPauseTimer !== null) {
      globalThis.clearTimeout(backgroundPauseTimer);
      backgroundPauseTimer = null;
    }
  };
}

function parseHubError(body: string, fallback: string): string {
  try {
    const parsed = JSON.parse(body) as { error?: { message?: string } | string };
    if (typeof parsed?.error === "string" && parsed.error.trim()) return parsed.error.trim();
    if (typeof parsed?.error === "object" && parsed.error?.message?.trim()) return parsed.error.message.trim();
  } catch {
    // ignore non-JSON bodies
  }
  return fallback;
}

export async function pushClientNameToSlot(
  host: SlotLifecycleHost,
  slot: HubSlot,
  cleanName: string,
  onSynced: (slot: HubSlot, name?: string, level?: PairingRecord["level"]) => void,
): Promise<void> {
  if (!slot.recovery && slot.phase !== "connected") return;
  const cur = await readySlot(host, slot);
  if (!cur) return;
  const epoch = slot.epoch;
  try {
    const res = await cur.request("POST", "/v1/devices/self/name", { name: cleanName });
    if (!isCurrent(host, slot, epoch) || slot.transport !== cur) return;
    if (res.status === 401) {
      host.onRevoked(slot, "客户端授权已失效或已被 Hub 吊销");
      return;
    }
    if (res.status >= 200 && res.status < 300) {
      const parsed = JSON.parse(res.body) as { name?: string; level?: string };
      onSynced(slot, parsed?.name || cleanName, parsed?.level);
    }
  } catch (err) {
    if (isUnauthorizedError(err) || !(err instanceof TransportError) || (!err.status && err.code !== "bad_config")) reportSlotFailure(host, slot, epoch, err);
  }
}

export async function renameSlotOnHub(
  host: SlotLifecycleHost,
  slot: HubSlot,
  name: string,
): Promise<void> {
  const cur = await readySlot(host, slot);
  if (!cur) {
    throw new Error("Hub 当前离线，无法重命名");
  }
  const epoch = slot.epoch;
  let res;
  try {
    res = await cur.request("POST", "/v1/hub/name", { name: name.trim() });
  } catch (err) {
    if (isUnauthorizedError(err) || !(err instanceof TransportError) || (!err.status && err.code !== "bad_config")) reportSlotFailure(host, slot, epoch, err);
    throw err;
  }
  if (res.status === 401) {
    const err = new TransportError("unauthorized", "客户端授权已失效或已被 Hub 吊销", 401);
    reportSlotFailure(host, slot, epoch, err);
    throw err;
  }
  if (!isCurrent(host, slot, epoch) || slot.transport !== cur) return;
  if (res.status === 403) {
    throw new Error(parseHubError(res.body, "需要该 Hub 的管理员权限才能修改 Hub 名称"));
  }
  if (res.status < 200 || res.status >= 300) {
    throw new Error(parseHubError(res.body, `修改 Hub 名称失败（HTTP ${res.status}）`));
  }
  applySlotInfoBody(slot, res.body, (patch) => host.persistRecord(slot, patch));
  host.onVisualChange();
}

export function applyRemoteTheme(dark: boolean | null, background: string): Promise<boolean> {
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
}
