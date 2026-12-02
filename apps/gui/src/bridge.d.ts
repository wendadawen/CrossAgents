// What the Tauri desktop bridge (tauriBridge.ts) exposes as `window.crossagents`. The
// desktop backend does all hub I/O; the token never reaches the page.

import type { UpdateMirrorConfig, UpdateMirrorMode } from "./lib/updateMirror";
import type { HostSummary } from "./state/hostTypes";

export type { UpdateMirrorConfig, UpdateMirrorMode };

export type HubResponse = { status: number; body: string };

/** Isolated desktop local Hub switch status (src-tauri/src/local_hub_switch.rs). */
export type LocalHubStatus = {
  installed: boolean;
  running: boolean;
  url?: string;
  hubId?: string;
  hostname?: string;
  runningVersion?: string;
  bundledVersion?: string;
  updateAvailable?: boolean;
};

/** Desktop-only local Hub lifecycle switch and one-click loopback device enrollment. */
export type LocalHubSwitch = {
  status(): Promise<LocalHubStatus>;
  start(): Promise<LocalHubStatus>;
  stop(): Promise<LocalHubStatus>;
  restart(): Promise<LocalHubStatus>;
  connect(): Promise<ConnectionState>;
};

/** Where the GUI's own update stands (src-tauri/src/updates.rs). Times are ISO strings. */
export type UpdateState =
  | { state: "manual"; current: string; reason: string }
  | { state: "idle"; current: string }
  | { state: "checking"; current: string }
  | { state: "latest"; current: string; checked_at: string }
  | { state: "available"; current: string; version: string; size?: number; checked_at: string }
  | { state: "downloading"; current: string; version: string; percent: number }
  | {
      state: "ready";
      current: string;
      version: string;
      permission_needed?: boolean;
      /** The 「自动安装更新」 switch, as the desktop last saw it. */
      auto_install?: boolean;
      /** The restart notice is counting down: whole seconds left before it installs. */
      restart_in?: number;
    }
  | { state: "installing"; current: string; version: string }
  | { state: "error"; current: string; message: string; checked_at: string };

/** Multi-Hub connection pool state. Never carries any device token. */
export type ConnectionState = {
  /** Active host id in the pool, or `""` when no host is paired/connected yet. */
  activeHostId: string;
  /** All known hosts in the uniform pool. */
  hosts: HostSummary[];
  /** Persisted client display name pushed to all connected Hubs. */
  clientName: string;
  /** Non-empty when one or more hosts were auto-removed due to device revocation. */
  revokedNotice?: string;
};
/** Pairing goes: redeem the code on the hub, open the tunnel/forward, check the device token. */
export type PairStep = "redeem" | "forward" | "check";

/** A console entry a browser tab logged (src-tauri/src/browser_console.js). */
export type BrowserConsoleEntry = { level: string; text: string; ts: number };

export type BookmarkLink = { kind: "url"; id: string; name: string; url: string };
export type BookmarkFolder = { kind: "folder"; id: string; name: string; children: BookmarkLink[] };
export type BookmarkEntry = BookmarkLink | BookmarkFolder;

export type ChromeTabInfo = {
  tab: string;
  rawId: number;
  url: string;
  title: string;
  active: boolean;
};

export type ChromeBridgeStatus = {
  connected: boolean;
  port: number;
  extensionDir: string;
  tabs: ChromeTabInfo[];
};

export type BrowserScrollResult = {
  ok: true;
  scroll_y?: number;
  max_scroll_y?: number;
  at_top?: boolean;
  at_bottom?: boolean;
};

export type BrowserProbeResult = {
  matched: boolean;
  url: string;
  title: string;
  readyState?: string;
};

/**
 * The built-in browser's tabs, as `window.crossagents.browser`
 * exposes them (tauriBridge.ts). Every call names the tab by its numeric id.
 */
export type BrowserBridge = {
  /** The page's interactive elements carrying `[ref=N]`, text content, url and title. */
  snapshot(wcId: number, opts?: { selector?: string; maxChars?: number }): Promise<{ text: string; url: string; title: string }>;
  click(wcId: number, ref: number): Promise<{ ok: true }>;
  type(wcId: number, ref: number, text: string, submit?: boolean, clear?: boolean): Promise<{ ok: true }>;
  select(wcId: number, ref: number, value: string): Promise<{ ok: true; selected_value: string; selected_label: string }>;
  press(wcId: number, key: string): Promise<{ ok: true }>;
  scroll(wcId: number, dy: number, ref?: number): Promise<BrowserScrollResult>;
  probe(wcId: number, cond: { text?: string; textGone?: string; selector?: string; url?: string }): Promise<BrowserProbeResult>;
  screenshot(wcId: number): Promise<{ base64: string; mime: "image/png" }>;
  console(wcId: number): Promise<BrowserConsoleEntry[]>;
  /** Hub-proxied workspace HTML preview URL for a scoped path. */
  scopedFileUrl?(scope: string, path: string): Promise<string>;
  /** The url of a new tab the page asked for (a `window.open` or `target=_blank` in a tab). */
  onOpenTab(listener: (url: string) => void): () => void;
  /** Reads the person's local Chrome / Edge bookmark bar. */
  bookmarks?(): Promise<{ source: string | null; entries: BookmarkEntry[] }>;
  /** Opens an http(s) URL in the person's external browser (Chrome). */
  openExternal?(url: string): Promise<{ ok: true }>;
  /** Status and open tabs of the companion Chrome extension bridge. */
  chromeStatus?(): Promise<ChromeBridgeStatus>;
  /** Runs a `browser_*` tool against a `chrome:<id>` tab in the person's real Chrome. */
  chromeAction?(payload: Record<string, unknown>): Promise<unknown>;
  /** Brings a `chrome:<id>` tab to the front in the person's real Chrome. */
  chromeActivate?(tab: string): Promise<{ ok: true }>;
  /** Opens the unpacked Chrome extension directory in the system file manager. */
  openExtensionFolder?(): Promise<{ dir: string }>;
};

export type NativeBrowserEvent = { kind: "started" | "finished"; url: string }
  | { kind: "title"; title: string }
  | { kind: "open"; url: string };

export type NativeBrowser = {
  create(id: number, url: string, onEvent: (event: NativeBrowserEvent) => void): Promise<void>;
  bounds(id: number, bounds: { x: number; y: number; width: number; height: number } | null): Promise<void>;
  navigate(id: number, url: string): Promise<void>;
  step(id: number, action: "back" | "forward" | "reload" | "stop"): Promise<void>;
  style(id: number, css: string): Promise<void>;
  close(id: number): Promise<void>;
};

export interface CrossAgentsBridge {
  /** The built-in browser (native child webviews); absent where the page has no tab of its own. */
  browser?: BrowserBridge;
  nativeBrowser?: NativeBrowser;
  /** Desktop-only isolated local Hub service switch (start/stop/one-click connect). */
  localHub?: LocalHubSwitch;
  /**
   * Uniform Multi-Hub client connection pool (desktop Tauri or mobile/web remote client).
   */
  connection?: {
    get(): Promise<ConnectionState>;
    /** Persists this client's display name and syncs it to all connected Hubs. */
    setClientName(name: string): Promise<ConnectionState>;
    /** Pairs a new host by a one-time code, adding it to the pool and activating it. */
    pairCode(code: string, deviceName?: string): Promise<ConnectionState>;
    /** Switches the active host in-place without reloading the window. */
    switchHost(hostId: string): Promise<ConnectionState>;
    /** Renames a connected host canonically via `POST /v1/hub/name` (requires Admin). */
    renameHost(hostId: string, name: string): Promise<ConnectionState>;
    /** Reconnects a specific host tunnel. */
    reconnectHost(hostId: string): Promise<ConnectionState>;
    /** Forgets a specific host pairing from this client only. */
    forgetHost(hostId: string): Promise<ConnectionState>;
    /** Dismisses the revocation notice banner after a host was auto-removed. */
    dismissRevokedNotice(): Promise<ConnectionState>;
    onState(listener: (state: ConnectionState) => void): () => void;
    onPairStep(listener: (step: PairStep) => void): () => void;
  };
  /** Forwards one API request to the active hub. Rejects when the hub cannot be reached. */
  request(method: string, path: string, body: string | null): Promise<HubResponse>;
  /** (Re)starts relaying `GET /v1/events`: live events, resuming by id after a drop. */
  startEvents(): void;
  /** Raw `data` of each SSE message. Returns an unsubscribe function. */
  onEvent(listener: (data: string) => void): () => void;
  /** "connecting", "connected" or "offline: <reason>". Returns an unsubscribe function. */
  onStatus(listener: (status: string) => void): () => void;
  /**
   * (Re)starts relaying a terminal's output (`GET /v1/terminals/{id}/output`) as `connection`,
   * reconnecting after a drop. A plain browser page has no relay, and so no terminals.
   */
  terminalStart?(id: string, connection: string): void;
  terminalStop?(id: string): void;
  /**
   * Each frame's raw `data` (`TerminalFrame`), and the relay's own `{"type":"reconnecting"}`
   * and `{"type":"gone"}`. Returns an unsubscribe function.
   */
  onTerminal?(listener: (id: string, data: string) => void): () => void;
  writeClipboard?(text: string): Promise<void>;
  /**
   * Opens a file of a scope (`scope` is its API prefix, e.g. `/v1/agents/Rex`; `path` is relative
   * to its root) with the system's default program via a Hub-downloaded temporary copy.
   */
  openPath?(scope: string, path: string, withApp?: string, line?: number): Promise<{ copy: boolean }>;
  listOpenApps?(): Promise<{ id: string; label: string }[]>;
  /** The page's theme changed: the window frame follows it (`dark: null` restores OS system theme and returns whether OS is dark). */
  setTheme?(theme: { dark: boolean | null; background: string; foreground: string }): Promise<boolean> | void;
  /**
   * A system notice (a toast). The main process drops it while the window is in front: with
   * the window focused the page already shows what happened.
   */
  notify?(notice: { title: string; body: string; agentId?: string }): void;
  /** The person clicked a notice: open that conversation. Returns an unsubscribe function. */
  onNoticeOpen?(listener: (agentId: string) => void): () => void;
  /** The GUI's update, and checking or installing it. `null`: this build does not update itself. */
  updates?: {
    get(): Promise<UpdateState | null>;
    check(): Promise<UpdateState | null>;
    download?(): void;
    install(): Promise<void> | void;
    onState(listener: (state: UpdateState) => void): () => void;
    getMirrorConfig?(): Promise<UpdateMirrorConfig>;
    setMirrorConfig?(mode: UpdateMirrorMode, customUrl: string): Promise<UpdateMirrorConfig>;
    /** The 「自动安装更新」 switch (desktop only). */
    getAutoInstall?(): Promise<boolean>;
    setAutoInstall?(enabled: boolean): Promise<boolean>;
    /**
     * Tells the desktop the person did something (`input`), and whether the page holds what a
     * restart would lose (`hold`), so it installs only once they are away (lib/autoUpdate.ts).
     */
    activity?(input: boolean, hold: boolean): void;
    /** 「稍后」 on the restart notice: put the automatic restart off. */
    snooze?(): void;
  };
  /** A window command from the page's menu (src-tauri/src/desktop.rs `window_command`). */
  command?(name: "drag" | "minimize" | "maximize" | "close" | "zoomIn" | "zoomOut" | "zoomReset" | "reload" | "devtools" | "fullscreen" | "quit"): void;
  /** Mobile / PWA / Android remote client extras (absent on desktop). */
  remoteClient?: RemoteClientBridge;
}

export type RemotePhase = "unpaired" | "connecting" | "connected" | "offline" | "revoked";

export interface RemotePairingRecord {
  /** Stable unique profile id for Multi-Hub storage. */
  id?: string;
  /** Canonical Hub identity from `/v1/info` (`hub_id`), used for deduplication. */
  hubId?: string;
  mode: "iroh" | "direct";
  endpoint?: string;
  relay?: string | null;
  customRelay?: boolean;
  addrs?: string[];
  baseUrl?: string;
  host: string;
  deviceId: string;
  deviceName: string;
  token: string;
  level?: string;
  pairedAt: string;
}

export interface RemoteLinkStatus {
  kind: "p2p" | "relay" | "direct";
  p2pState: "idle" | "connecting" | "active" | "fallback";
  p2pNote?: string;
}

export interface RemoteClientSnapshot {
  platform: "android" | "web";
  phase: RemotePhase;
  detail: string;
  pairing: RemotePairingRecord | null;
  activeHostId?: string;
  hosts?: HostSummary[];
  clientName?: string;
  linkStatus?: RemoteLinkStatus;
  connectedRelay?: string;
  /** Non-empty when one or more hosts were auto-removed due to device revocation. */
  revokedNotice?: string;
}

export interface RemoteRelayDiagItem {
  url: string;
  host: string;
  httpOk: boolean;
  httpMs: number;
  httpDetail: string;
  wsOk: boolean;
  wsMs: number;
  wsDetail: string;
}

export type RemotePushSupport =
  | { supported: true; permission: NotificationPermission }
  | { supported: false; reason: string };

export interface RemoteClientBridge {
  readonly platform: "android" | "web";
  getSnapshot(): RemoteClientSnapshot;
  onSnapshot(listener: (snapshot: RemoteClientSnapshot) => void): () => void;
  getClientName(): string;
  setClientName(name: string): Promise<void>;
  pairWithRecord(record: RemotePairingRecord): Promise<void>;
  switchHost(hostId: string): Promise<void>;
  renameHost(hostId: string, name: string): Promise<void>;
  reconnectHost(hostId: string): Promise<void>;
  forgetHost(hostId: string): Promise<void>;
  dismissRevokedNotice(): void;
  reconnectNow(): Promise<void>;
  runRelayDiagnostics(preferredRelay?: string | null): Promise<RemoteRelayDiagItem[]>;
  getPushSupport(): RemotePushSupport;
  getCurrentPushEndpoint(): Promise<string | null>;
  enableWebPush(): Promise<string>;
  disableWebPush(): Promise<void>;
  sendTestPush(endpoint?: string | null): Promise<{ sent: number; failed: number }>;
  forceRefreshPwa(): Promise<void>;
  getKeepAliveConfig?(): {
    supported: boolean;
    enabled: boolean;
    running: boolean;
    ignoringBatteryOptimizations: boolean;
  };
  setKeepAliveEnabled?(enabled: boolean): void;
  requestIgnoreBatteryOptimizations?(): boolean;
}

declare global {
  interface Window {
    crossagents?: CrossAgentsBridge;
  }
}
