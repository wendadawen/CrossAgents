import {
  defaultCapabilitiesFor,
  type HostCapabilities,
  type NoticePayload,
  type PlatformHost,
  type StoragePort,
  type TransportMode,
} from "../../../packages/core/src/host.ts";

export interface WebHostOptions {
  readonly transport?: Extract<TransportMode, "webrtc-wasm" | "direct-https">;
  readonly capabilities?: Partial<HostCapabilities>;
  readonly storage?: StoragePort;
  readonly writeClipboard?: (text: string) => Promise<void>;
  readonly openExternal?: (url: string) => Promise<void>;
  readonly notify?: (notice: NoticePayload) => Promise<void> | void;
}

function webStorage(): StoragePort {
  const mem = new Map<string, string>();
  const store = typeof globalThis.localStorage !== "undefined" ? globalThis.localStorage : null;
  return {
    get: (key) => {
      try {
        return store ? store.getItem(key) : (mem.get(key) ?? null);
      } catch {
        return mem.get(key) ?? null;
      }
    },
    set: (key, value) => {
      try {
        if (store) store.setItem(key, value);
        else mem.set(key, value);
      } catch {
        mem.set(key, value);
      }
    },
    remove: (key) => {
      try {
        if (store) store.removeItem(key);
        else mem.delete(key);
      } catch {
        mem.delete(key);
      }
    },
  };
}

/**
 * Thin web/PWA `PlatformHost` adapter (WebRTC/WASM transport, Web Push notifications,
 * `visualViewport` keyboard adaptation).
 */
export function createWebHost(options: WebHostOptions = {}): PlatformHost {
  return {
    kind: "web",
    transport: options.transport ?? "webrtc-wasm",
    capabilities: defaultCapabilitiesFor("web", options.capabilities),
    storage: options.storage ?? webStorage(),
    clipboard: {
      writeText: async (text) => {
        if (options.writeClipboard) {
          await options.writeClipboard(text);
          return;
        }
        await globalThis.navigator?.clipboard?.writeText?.(text);
      },
    },
    external: {
      openUrl: async (url) => {
        if (options.openExternal) {
          await options.openExternal(url);
          return;
        }
        if (typeof globalThis.open === "function") {
          globalThis.open(url, "_blank", "noopener,noreferrer");
        }
      },
    },
    notify: {
      send: (notice) => {
        if (options.notify) return options.notify(notice);
        if (typeof globalThis.Notification === "function" && globalThis.Notification.permission === "granted") {
          new globalThis.Notification(notice.title, { body: notice.body });
        }
      },
    },
  };
}
