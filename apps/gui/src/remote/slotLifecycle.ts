import { registerServiceWorker } from "./push.ts";
import {
  applySlotInfoBody,
  refreshSlotHubStatus,
  refreshSlotPairingMeta,
  teardownSlot,
  type HubSlot,
  type SlotSyncCallbacks,
} from "./hubSlot.ts";
import { isCancelledError, isUnauthorizedError, transitionSlot, type SlotEvent } from "./slotMachine.ts";
import type { HubTransport } from "./transport/index.ts";
import type { PairingRecord } from "./types.ts";

const BACKOFF_MS = [1500, 3000, 5000, 10_000];
const SSE_RETRY_DELAYS_MS = [500, 1000, 2000, 4000, 8000];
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
  emitActiveStatus: (force?: boolean) => void;
  callbacksFor: (slot: HubSlot, t: HubTransport, epoch: number) => SlotSyncCallbacks;
}

function errorMessage(err: unknown, fallback = "连接已断开"): string {
  return err instanceof Error && err.message ? err.message : fallback;
}

/** Reads `slot.phase` across `await` boundaries without stale TS narrowing. */
function isSlotRevoked(slot: HubSlot): boolean {
  return slot.phase === "revoked";
}

export function scheduleSlotReconnect(host: SlotLifecycleHost, slot: HubSlot, recordEpoch: number): void {
  if (slot.reconnectTimer !== null) {
    globalThis.clearTimeout(slot.reconnectTimer);
    slot.reconnectTimer = null;
  }
  if (!host.slots.has(slot.id) || slot.phase === "revoked" || slot.pausedByBackground || recordEpoch !== slot.epoch) {
    return;
  }
  const waitMs = BACKOFF_MS[Math.min(slot.backoffIdx, BACKOFF_MS.length - 1)];
  slot.backoffIdx = Math.min(slot.backoffIdx + 1, BACKOFF_MS.length - 1);
  slot.reconnectTimer = globalThis.setTimeout(() => {
    slot.reconnectTimer = null;
    if (host.slots.has(slot.id) && slot.phase !== "revoked" && !slot.pausedByBackground && recordEpoch === slot.epoch) {
      void connectSlot(host, slot);
    }
  }, waitMs);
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

export async function attachSlotEvents(
  host: SlotLifecycleHost,
  slot: HubSlot,
  t: HubTransport,
  epoch: number,
  attempt: number,
): Promise<void> {
  if (epoch !== slot.epoch || slot.transport !== t || t.isClosed() || !host.slots.has(slot.id) || isSlotRevoked(slot)) {
    return;
  }
  if (slot.sseRetryTimer !== null) {
    globalThis.clearTimeout(slot.sseRetryTimer);
    slot.sseRetryTimer = null;
  }
  slot.sseHandle?.cancel();
  slot.sseHandle = null;

  const handleStreamFailure = (err: unknown, fallbackMsg: string) => {
    if (epoch !== slot.epoch || !host.slots.has(slot.id) || slot.pausedByBackground) return;
    if (isUnauthorizedError(err)) {
      host.onRevoked(slot, errorMessage(err, "客户端授权已被 Hub 吊销"));
      return;
    }
    if (!t.isClosed() && slot.transport === t && slot.sseRetryAttempt < SSE_RETRY_DELAYS_MS.length) {
      const delayMs = SSE_RETRY_DELAYS_MS[slot.sseRetryAttempt];
      slot.sseRetryAttempt += 1;
      const nextAttempt = slot.sseRetryAttempt;
      slot.sseRetryTimer = globalThis.setTimeout(() => {
        slot.sseRetryTimer = null;
        void attachSlotEvents(host, slot, t, epoch, nextAttempt);
      }, delayMs);
      return;
    }
    host.applyEvent(slot, { type: "offline", detail: errorMessage(err, fallbackMsg) }, true);
    scheduleSlotReconnect(host, slot, epoch);
  };

  try {
    // Resume strictly from `slot.lastSeq` (solely advanced by delivered SSE events).
    const seq = slot.lastSeq ?? 0;
    const handle = await t.subscribeEvents(
      seq > 0 ? seq : undefined,
      (raw) => {
        if (epoch === slot.epoch && host.slots.has(slot.id)) host.onRawEvent(slot, raw);
      },
      (err) => handleStreamFailure(err, "实时连接已断开，正在重连…"),
    );
    if (epoch !== slot.epoch || slot.transport !== t || !host.slots.has(slot.id) || isSlotRevoked(slot)) {
      handle.cancel();
      return;
    }
    slot.sseHandle = handle;
    if (attempt > 0 && slot.phase === "connected" && slot.id === host.getActiveId()) {
      host.emitActiveStatus(true);
    }
  } catch (err) {
    handleStreamFailure(err, "实时事件流连接失败，正在重连…");
  }
}

export async function connectSlot(host: SlotLifecycleHost, slot: HubSlot): Promise<void> {
  if (!host.slots.has(slot.id) || isSlotRevoked(slot)) return;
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
  if (epoch !== slot.epoch || !host.slots.has(slot.id) || isSlotRevoked(slot)) return;

  try {
    const t = await host.connectTransport(slot.record, (stage) => {
      if (epoch === slot.epoch && host.slots.has(slot.id)) {
        host.applyEvent(slot, { type: "dial_stage", detail: stage });
      }
    });
    if (epoch !== slot.epoch || !host.slots.has(slot.id) || isSlotRevoked(slot)) {
      await t.close().catch(() => {});
      return;
    }

    slot.transport = t;
    slot.linkStatus = t.linkStatus;
    slot.connectedRelay = t.connectedRelay;
    slot.linkUnsub =
      t.onLinkStatusChange?.((status) => {
        if (epoch !== slot.epoch) return;
        slot.linkStatus = status;
        host.onVisualChange();
      }) ?? null;
    slot.closeUnsub =
      t.onClosed?.(() => {
        if (epoch !== slot.epoch || slot.transport !== t || slot.pausedByBackground) return;
        if (slot.sseRetryTimer !== null) {
          globalThis.clearTimeout(slot.sseRetryTimer);
          slot.sseRetryTimer = null;
        }
        slot.sseHandle?.cancel();
        slot.sseHandle = null;
        if (!isSlotRevoked(slot) && host.slots.has(slot.id)) {
          host.applyEvent(slot, { type: "offline", detail: "连接已断开，正在重连…" }, true);
          scheduleSlotReconnect(host, slot, epoch);
        }
      }) ?? null;

    if (slot.record.mode === "iroh" && t.connectedRelay && t.connectedRelay !== slot.record.relay) {
      host.persistRecord(slot, { relay: t.connectedRelay });
    }
    slot.backoffIdx = 0;
    slot.sseRetryAttempt = 0;
    await attachSlotEvents(host, slot, t, epoch, 0);
    if (epoch !== slot.epoch || slot.transport !== t || !host.slots.has(slot.id) || isSlotRevoked(slot)) {
      return;
    }
    host.applyEvent(slot, { type: "connected" }, true);
    const cb = host.callbacksFor(slot, t, epoch);
    void refreshSlotHubStatus(slot, t, cb);
    void refreshSlotPairingMeta(slot, t, cb, host.getClientName());
  } catch (err) {
    if (epoch !== slot.epoch || !host.slots.has(slot.id) || isSlotRevoked(slot)) return;
    if (isUnauthorizedError(err)) {
      host.onRevoked(slot, errorMessage(err, "客户端授权已被 Hub 吊销"));
    } else if (!isCancelledError(err)) {
      host.applyEvent(slot, { type: "offline", detail: errorMessage(err, "连接 Hub失败，正在重连…") }, true);
      scheduleSlotReconnect(host, slot, epoch);
    }
  }
}

export async function pauseBackgroundSlots(host: SlotLifecycleHost): Promise<void> {
  if (typeof document !== "undefined" && document.visibilityState !== "hidden") return;
  const activeId = host.getActiveId();
  let changed = false;
  const tasks: Promise<void>[] = [];
  for (const slot of host.slots.values()) {
    if (slot.id === activeId || isSlotRevoked(slot)) continue;
    slot.pausedByBackground = true;
    slot.epoch += 1;
    tasks.push(teardownSlot(slot));
    const next = transitionSlot({ phase: slot.phase, detail: slot.detail }, { type: "bg_pause" });
    slot.phase = next.phase;
    slot.detail = next.detail;
    changed = true;
  }
  await Promise.all(tasks);
  if (changed) host.onVisualChange();
}

export async function wakeSlot(
  host: SlotLifecycleHost,
  slot: HubSlot,
  forceProbe: boolean,
  sleptMs: number,
): Promise<void> {
  if (!host.slots.has(slot.id) || isSlotRevoked(slot) || slot.wakeChecking) return;
  const cur = slot.transport;
  if (slot.pausedByBackground || !cur || cur.isClosed()) {
    if (slot.phase !== "connecting") {
      slot.backoffIdx = 0;
      await connectSlot(host, slot);
    }
    return;
  }
  const probeThresholdMs = host.platform === "android" ? 15_000 : 3000;
  if ((forceProbe || sleptMs >= probeThresholdMs) && cur.wakeCheck) {
    slot.wakeChecking = true;
    try {
      const result = await cur.wakeCheck();
      if (slot.transport !== cur || !host.slots.has(slot.id) || isSlotRevoked(slot)) return;
      if (result === "dead") {
        slot.backoffIdx = 0;
        await connectSlot(host, slot);
        return;
      }
      if (!slot.sseHandle) void attachSlotEvents(host, slot, cur, slot.epoch, 0);
      void refreshSlotHubStatus(slot, cur, host.callbacksFor(slot, cur, slot.epoch));
    } finally {
      slot.wakeChecking = false;
    }
  } else {
    if (!slot.sseHandle) void attachSlotEvents(host, slot, cur, slot.epoch, 0);
  }
}

/** Binds page wake/sleep listeners; the returned disposer removes every one of them. */
export function bindBrowserLifecycle(host: SlotLifecycleHost, onAndroidWake: () => void): () => void {
  let hiddenAt = 0;
  let backgroundPauseTimer: ReturnType<typeof setTimeout> | null = null;
  const onWake = async (forceProbe: boolean) => {
    if (typeof document !== "undefined" && document.visibilityState === "hidden") {
      hiddenAt = Date.now();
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
    if (host.platform === "web") void registerServiceWorker();
    if (host.platform === "android") onAndroidWake();
    const sleptMs = hiddenAt > 0 ? Date.now() - hiddenAt : 0;
    hiddenAt = 0;
    await Promise.all([...host.slots.values()].map((slot) => wakeSlot(host, slot, forceProbe, sleptMs)));
  };

  const disposers: Array<() => void> = [];
  const listen = <T extends EventTarget>(target: T, type: string, handler: (ev: Event) => void) => {
    target.addEventListener(type, handler);
    disposers.push(() => target.removeEventListener(type, handler));
  };
  if (typeof document !== "undefined") listen(document, "visibilitychange", () => { void onWake(false); });
  if (typeof window !== "undefined") {
    listen(window, "pageshow", () => { void onWake(true); });
    listen(window, "online", () => { void onWake(true); });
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
  const cur = slot.transport;
  if (!cur || cur.isClosed() || slot.phase !== "connected") return;
  try {
    const res = await cur.request("POST", "/v1/devices/self/name", { name: cleanName });
    if (res.status === 401) {
      host.onRevoked(slot, "客户端授权已失效或已被 Hub 吊销");
      return;
    }
    if (res.status >= 200 && res.status < 300) {
      const parsed = JSON.parse(res.body) as { name?: string; level?: string };
      onSynced(slot, parsed?.name || cleanName, parsed?.level);
    }
  } catch (err) {
    if (isUnauthorizedError(err)) {
      host.onRevoked(slot, errorMessage(err, "客户端授权已被 Hub 吊销"));
    }
  }
}

export async function renameSlotOnHub(
  host: SlotLifecycleHost,
  slot: HubSlot,
  name: string,
): Promise<void> {
  const cur = slot.transport;
  if (!cur || cur.isClosed() || slot.phase !== "connected") {
    throw new Error("Hub 当前离线，无法重命名");
  }
  try {
    const res = await cur.request("POST", "/v1/hub/name", { name: name.trim() });
    if (res.status === 401) {
      host.onRevoked(slot, "客户端授权已失效或已被 Hub 吊销");
      throw new Error("客户端授权已失效或已被 Hub 吊销");
    }
    if (res.status === 403) {
      throw new Error(parseHubError(res.body, "需要该 Hub 的管理员权限才能修改 Hub 名称"));
    }
    if (res.status < 200 || res.status >= 300) {
      throw new Error(parseHubError(res.body, `修改 Hub 名称失败（HTTP ${res.status}）`));
    }
    applySlotInfoBody(slot, res.body, (patch) => host.persistRecord(slot, patch));
    host.onVisualChange();
  } catch (err) {
    if (isUnauthorizedError(err)) {
      const msg = errorMessage(err, "客户端授权已被 Hub 吊销");
      host.onRevoked(slot, msg);
      throw new Error(msg);
    }
    throw err instanceof Error ? err : new Error(String(err));
  }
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
