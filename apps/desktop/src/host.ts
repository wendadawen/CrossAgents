import {
  defaultCapabilitiesFor,
  type HostCapabilities,
  type NoticePayload,
  type PlatformHost,
  type StoragePort,
  type TransportMode,
} from "../../../packages/core/src/host.ts";

export interface DesktopHostOptions {
  readonly transport?: Extract<TransportMode, "local-hub" | "iroh-quic" | "direct-https">;
  readonly capabilities?: Partial<HostCapabilities>;
  readonly storage?: StoragePort;
  readonly writeClipboard?: (text: string) => Promise<void>;
  readonly openExternal?: (url: string) => Promise<void>;
  readonly openPath?: (scope: string, path: string, withApp?: string, line?: number) => Promise<{ copy: boolean }>;
  readonly listOpenApps?: () => Promise<{ id: string; label: string }[]>;
  readonly notify?: (notice: NoticePayload) => Promise<void> | void;
}

function browserStorage(): StoragePort {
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
 * Thin desktop `PlatformHost` adapter (Tauri local hub + direct/iroh tunnel, native paths,
 * desktop notifications, window/titlebar controls).
 */
export function createDesktopHost(options: DesktopHostOptions = {}): PlatformHost {
  const storage = options.storage ?? browserStorage();
  return {
    kind: "desktop",
    transport: options.transport ?? "local-hub",
    capabilities: defaultCapabilitiesFor("desktop", options.capabilities),
    storage,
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
      openPath: options.openPath,
      listOpenApps: options.listOpenApps,
    },
    notify: {
      send: (notice) => options.notify?.(notice),
    },
  };
}
