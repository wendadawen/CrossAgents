// Pure domain platform host contract & headless in-memory host for deterministic testing.
// Zero React, DOM (`window`/`document`), Tauri, or `apps/*` dependencies.

export type HostKind = "desktop" | "mobile" | "web";

export type TransportMode = "local-hub" | "iroh-quic" | "direct-https" | "webrtc-wasm";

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
  readonly pickFolder: boolean;
  readonly clipboard: boolean;
  readonly windowCommands: boolean;
  readonly titlebarDrag: boolean;
  readonly safeAreaInsets: boolean;
  readonly backGesture: boolean;
  readonly virtualKeyboardResize: boolean;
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
  openPath?(scope: string, path: string): Promise<{ copy: boolean }>;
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
  pickFolder: true,
  clipboard: true,
  windowCommands: true,
  titlebarDrag: true,
  safeAreaInsets: false,
  backGesture: false,
  virtualKeyboardResize: false,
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
  pickFolder: false,
  clipboard: true,
  windowCommands: false,
  titlebarDrag: false,
  safeAreaInsets: true,
  backGesture: true,
  virtualKeyboardResize: true,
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
  pickFolder: false,
  clipboard: true,
  windowCommands: false,
  titlebarDrag: false,
  safeAreaInsets: true,
  backGesture: false,
  virtualKeyboardResize: true,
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
  web: "webrtc-wasm",
};

/** Canonical capability defaults for each target shell kind, with optional overrides. */
export function defaultCapabilitiesFor(
  kind: HostKind,
  overrides?: Partial<HostCapabilities>,
): HostCapabilities {
  return { ...CAPABILITIES_BY_KIND[kind], ...overrides };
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
