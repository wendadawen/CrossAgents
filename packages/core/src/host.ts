// Pure domain platform host contract & headless in-memory host for deterministic testing.
// Zero React, DOM (`window`/`document`), Tauri, or `apps/*` dependencies.

export type HostKind = "desktop" | "mobile" | "web";

export type TransportMode = "local-hub" | "iroh-quic" | "direct-https" | "iroh-wasm";

export interface HostCapabilities {
  readonly localHub: boolean;
  readonly tunnel: boolean;
  readonly terminal: boolean;
  readonly browser: boolean;
  readonly nativeBrowser: boolean;
  readonly pairing: boolean;
  readonly updates: boolean;
  readonly notify: boolean;
  readonly openPath: boolean;
  readonly openExternal: boolean;
  readonly clipboard: boolean;
  readonly windowCommands: boolean;
  readonly webPush: boolean;
}

export interface StoragePort {
  get(key: string): string | null;
  set(key: string, value: string): void;
  remove(key: string): void;
}

export interface ClipboardPort {
  writeText(text: string): Promise<void>;
}

export interface OpenExternalPort {
  openUrl(url: string): Promise<void>;
  openPath?(scope: string, path: string, withApp?: string, line?: number): Promise<{ copy: boolean }>;
  listOpenApps?(): Promise<{ id: string; label: string }[]>;
}

export interface NoticePayload {
  readonly title: string;
  readonly body: string;
  readonly agentId?: string;
}

export interface NotifyPort {
  send(notice: NoticePayload): Promise<void> | void;
}

export interface PlatformHost {
  readonly kind: HostKind;
  readonly transport: TransportMode;
  readonly capabilities: HostCapabilities;
  readonly storage: StoragePort;
  readonly clipboard: ClipboardPort;
  readonly external: OpenExternalPort;
  readonly notify: NotifyPort;
}

const DESKTOP_CAPABILITIES: HostCapabilities = {
  localHub: true,
  tunnel: true,
  terminal: true,
  browser: true,
  nativeBrowser: true,
  pairing: true,
  updates: true,
  notify: true,
  openPath: true,
  openExternal: true,
  clipboard: true,
  windowCommands: true,
  webPush: false,
};

const MOBILE_CAPABILITIES: HostCapabilities = {
  localHub: false,
  tunnel: true,
  terminal: false,
  browser: false,
  nativeBrowser: false,
  pairing: true,
  updates: true,
  notify: true,
  openPath: false,
  openExternal: true,
  clipboard: true,
  windowCommands: false,
  webPush: false,
};

const WEB_CAPABILITIES: HostCapabilities = {
  localHub: false,
  tunnel: true,
  terminal: false,
  browser: false,
  nativeBrowser: false,
  pairing: true,
  updates: false,
  notify: true,
  openPath: false,
  openExternal: true,
  clipboard: true,
  windowCommands: false,
  webPush: true,
};

const CAPABILITIES_BY_KIND: Record<HostKind, HostCapabilities> = {
  desktop: DESKTOP_CAPABILITIES,
  mobile: MOBILE_CAPABILITIES,
  web: WEB_CAPABILITIES,
};

const DEFAULT_TRANSPORT_BY_KIND: Record<HostKind, TransportMode> = {
  desktop: "local-hub",
  mobile: "iroh-quic",
  web: "iroh-wasm",
};

/** Canonical capability defaults for each target shell kind, with optional overrides. */
export function defaultCapabilitiesFor(
  kind: HostKind,
  overrides?: Partial<HostCapabilities>,
): HostCapabilities {
  return { ...CAPABILITIES_BY_KIND[kind], ...overrides };
}

export interface BrowserHostOptions {
  readonly kind: HostKind;
  readonly transport?: TransportMode;
  readonly capabilities?: Partial<HostCapabilities>;
  readonly storage?: StoragePort;
  readonly writeClipboard?: (text: string) => Promise<void>;
  readonly openExternal?: (url: string) => Promise<void>;
  readonly openPath?: OpenExternalPort["openPath"];
  readonly listOpenApps?: OpenExternalPort["listOpenApps"];
  readonly notify?: (notice: NoticePayload) => Promise<void> | void;
}

function createBrowserStorage(): StoragePort {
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

/** Shared browser/WebView `PlatformHost` builder used by desktop, mobile, and web shell adapters. */
export function createBrowserHost(options: BrowserHostOptions): PlatformHost {
  const { kind } = options;
  return {
    kind,
    transport: options.transport ?? DEFAULT_TRANSPORT_BY_KIND[kind],
    capabilities: defaultCapabilitiesFor(kind, options.capabilities),
    storage: options.storage ?? createBrowserStorage(),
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
      ...(options.openPath ? { openPath: options.openPath } : {}),
      ...(options.listOpenApps ? { listOpenApps: options.listOpenApps } : {}),
    },
    notify: {
      send: (notice) => options.notify?.(notice),
    },
  };
}

export interface MemoryHost extends PlatformHost {
  readonly writtenClipboard: string[];
  readonly openedUrls: string[];
  readonly openedPaths: Array<{ readonly scope: string; readonly path: string }>;
  readonly notifications: NoticePayload[];
}

export interface MemoryHostOptions {
  readonly kind?: HostKind;
  readonly transport?: TransportMode;
  readonly capabilities?: Partial<HostCapabilities>;
  readonly initialStorage?: Record<string, string>;
}

/** Deterministic in-memory `PlatformHost` for headless unit tests and SSR-safe tooling. */
export function createMemoryHost(options: MemoryHostOptions = {}): MemoryHost {
  const kind: HostKind = options.kind ?? "desktop";
  const transport: TransportMode = options.transport ?? DEFAULT_TRANSPORT_BY_KIND[kind];
  const store = new Map<string, string>(Object.entries(options.initialStorage ?? {}));
  const writtenClipboard: string[] = [];
  const openedUrls: string[] = [];
  const openedPaths: Array<{ readonly scope: string; readonly path: string }> = [];
  const notifications: NoticePayload[] = [];

  return {
    kind,
    transport,
    capabilities: defaultCapabilitiesFor(kind, options.capabilities),
    writtenClipboard,
    openedUrls,
    openedPaths,
    notifications,
    storage: {
      get: (key) => store.get(key) ?? null,
      set: (key, value) => {
        store.set(key, value);
      },
      remove: (key) => {
        store.delete(key);
      },
    },
    clipboard: {
      writeText: async (text) => {
        writtenClipboard.push(text);
      },
    },
    external: {
      openUrl: async (url) => {
        openedUrls.push(url);
      },
      openPath: async (scope, path) => {
        openedPaths.push({ scope, path });
        return { copy: false };
      },
    },
    notify: {
      send: (notice) => {
        notifications.push(notice);
      },
    },
  };
}
