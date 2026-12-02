import type {
  ConnectionState,
  CrossAgentsBridge,
  HubResponse,
  LocalHubStatus,
  PairStep,
  UpdateState,
} from "./bridge";
import type { NativeBrowserEvent } from "./browserBridge";
import type { UpdateMirrorConfig, UpdateMirrorMode } from "./lib/updateMirror";

type StreamFrame =
  | { type: "connected" }
  | { type: "event"; data: string; id: string };

type TauriCore = {
  invoke<T>(command: string, args: Record<string, unknown>): Promise<T>;
  Channel: new <T>(onmessage: (message: T) => void) => object;
};

/** Installs the Tauri implementation of the shared desktop bridge. */
export function installTauriBridge() {
  const tauri = (window as Window & { __TAURI__?: { core?: TauriCore } }).__TAURI__?.core;
  if (!tauri || window.crossagents) return;
  const { Channel, invoke } = tauri;

  const events = new Set<(data: string) => void>();
  const statuses = new Set<(status: string) => void>();
  const terminals = new Set<(id: string, data: string) => void>();
  const terminalStarts = new Map<string, Promise<void>>();
  const noticeListeners = new Set<(agent: string) => void>();
  const connectionListeners = new Set<(state: ConnectionState) => void>();
  const pairListeners = new Set<(step: PairStep) => void>();
  let connectionPoll: ReturnType<typeof setInterval> | undefined;
  let latestConnection = "";
  let activeHostId: string | undefined;
  let started = false;
  let lastId: string | null = null;
  let relayEpoch = 0;
  let wakeSleep: (() => void) | undefined;
  const setStatus = (status: string) => statuses.forEach((listener) => listener(status));

  async function relayLoop(epoch: number) {
    while (epoch === relayEpoch) {
      setStatus("connecting");
      const frames = new Channel<StreamFrame>((frame) => {
        if (epoch !== relayEpoch) return;
        if (frame.type === "connected") {
          setStatus("connected");
        } else {
          if (frame.id) lastId = frame.id;
          events.forEach((listener) => listener(frame.data));
        }
      });
      try {
        await invoke("hub_events", { lastId, frames });
        if (epoch !== relayEpoch) return;
        setStatus("offline: event stream ended");
      } catch (error) {
        if (epoch !== relayEpoch) return;
        setStatus(`offline: ${String(error)}`);
      }
      if (epoch !== relayEpoch) return;
      await new Promise<void>((resolve) => {
        let settled = false;
        const finish = () => {
          if (settled) return;
          settled = true;
          clearTimeout(timer);
          if (wakeSleep === finish) wakeSleep = undefined;
          resolve();
        };
        const timer = setTimeout(finish, 2000);
        wakeSleep = finish;
      });
    }
  }

  function restartRelay() {
    relayEpoch += 1;
    lastId = null;
    wakeSleep?.();
    if (started) void relayLoop(relayEpoch);
  }

  const hostIdOf = (state: ConnectionState): string => state.activeHostId || "";

  const emitConnection = (state: ConnectionState) => {
    const nextHostId = hostIdOf(state);
    const switched = activeHostId !== undefined && activeHostId !== nextHostId;
    activeHostId = nextHostId;
    if (switched) restartRelay();
    const key = JSON.stringify(state);
    if (key !== latestConnection) {
      latestConnection = key;
      connectionListeners.forEach((listener) => listener(state));
    }
    return state;
  };
  const getConnection = () => invoke<ConnectionState>("connection_get", {}).then(emitConnection);
  const changeConnection = async (command: string, args: Record<string, unknown>, reload: boolean) => {
    const state = emitConnection(await invoke<ConnectionState>(command, args));
    if (reload) location.reload();
    return state;
  };
  const switchConnection = async (command: string, args: Record<string, unknown>) => {
    const prevHostId = activeHostId;
    const state = await invoke<ConnectionState>(command, args);
    const nextHostId = hostIdOf(state);
    if (prevHostId === undefined && nextHostId !== "") {
      activeHostId = "__initial__";
    }
    return emitConnection(state);
  };
  const steps = () => new Channel<PairStep>((step) => pairListeners.forEach((listener) => listener(step)));
  const browserLinks = new Set<(url: string) => void>();
  const updateListeners = new Set<(state: UpdateState) => void>();
  const noopUpdateEvents = () => new Channel<UpdateState>(() => {});
  let updateWatchStarted = false;
  const ensureUpdateWatch = () => {
    if (updateWatchStarted) return;
    updateWatchStarted = true;
    const channel = new Channel<UpdateState>((state) => updateListeners.forEach((listener) => listener(state)));
    void invoke("updates_watch", { events: channel }).catch((error: unknown) => {
      updateWatchStarted = false;
      console.warn(error);
    });
  };
  const getUpdate = () => invoke<UpdateState>("updates_get", {});
  const checkUpdate = () => invoke<UpdateState>("updates_check", { events: noopUpdateEvents() });
  const getMirrorConfig = () => invoke<UpdateMirrorConfig>("updates_get_mirror", {});
  const setMirrorConfig = (mode: UpdateMirrorMode, customUrl: string) =>
    invoke<UpdateMirrorConfig>("updates_set_mirror", { mode, customUrl });
  function browserAction<T>(id: number, action: Record<string, unknown>) {
    return invoke<T>("browser_action", { id, action });
  }
  let noticesRegistered = false;

  const bridge: CrossAgentsBridge = {
    updates: {
      get: getUpdate,
      check: checkUpdate,
      install() { void invoke("updates_install", { events: noopUpdateEvents() }).catch(console.warn); },
      getMirrorConfig,
      setMirrorConfig,
      getAutoInstall: () => invoke<boolean>("updates_get_auto_install", {}),
      setAutoInstall: (enabled) => invoke<boolean>("updates_set_auto_install", { enabled }),
      activity(input, hold) { void invoke("updates_activity", { input, hold }).catch(() => {}); },
      snooze() { void invoke("updates_snooze", {}).catch(console.warn); },
      onState(listener) {
        updateListeners.add(listener);
        ensureUpdateWatch();
        return () => updateListeners.delete(listener);
      },
    },
    localHub: {
      status: () => invoke<LocalHubStatus>("local_hub_status", {}),
      start: () => invoke<LocalHubStatus>("local_hub_start", {}),
      stop: () => invoke<LocalHubStatus>("local_hub_stop", {}),
      restart: () => invoke<LocalHubStatus>("local_hub_restart", {}),
      connect: () => switchConnection("local_hub_connect", {}),
    },
    nativeBrowser: {
      create: (id, url, onEvent) => invoke("browser_create", {
        id, url, events: new Channel<NativeBrowserEvent>((event) => {
          if (event.kind === "open") browserLinks.forEach((listener) => listener(event.url));
          else onEvent(event);
        }),
      }),
      bounds: (id, bounds) => invoke("browser_bounds", { id, bounds }),
      navigate: (id, url) => invoke("browser_navigate", { id, url }),
      step: (id, action) => invoke("browser_step", { id, action }),
      style: (id, css) => invoke("browser_style", { id, css }),
      close: (id) => invoke("browser_close", { id }),
    },
    browser: {
      snapshot: (id, opts) => browserAction(id, {
        action: "snapshot",
        ...(opts?.selector ? { selector: opts.selector } : {}),
        ...(opts?.maxChars !== undefined ? { max_chars: opts.maxChars } : {}),
      }),
      click: (id, reference) => browserAction(id, { action: "click", reference }),
      type: (id, reference, text, submit = false, clear = true) => browserAction(id, { action: "type", reference, text, submit, clear }),
      select: (id, reference, value) => browserAction(id, { action: "select", reference, value }),
      press: (id, key) => browserAction(id, { action: "press", key }),
      scroll: (id, dy, reference) => browserAction(id, {
        action: "scroll",
        dy,
        ...(reference !== undefined ? { reference } : {}),
      }),
      probe: (id, cond) => browserAction(id, {
        action: "probe",
        ...(cond.text ? { text: cond.text } : {}),
        ...(cond.textGone ? { text_gone: cond.textGone } : {}),
        ...(cond.selector ? { selector: cond.selector } : {}),
        ...(cond.url ? { url: cond.url } : {}),
      }),
      screenshot: (id) => invoke("browser_screenshot", { id }),
      console: (id) => browserAction(id, { action: "console" }),
      scopedFileUrl: (scope, path) => invoke("browser_file_url", { scope, path }),
      bookmarks: () => invoke("browser_bookmarks", {}),
      openExternal: (url) => invoke("browser_open_external", { url }),
      chromeStatus: () => invoke("chrome_status", {}),
      openExtensionFolder: () => invoke("chrome_open_extension", {}),
      chromeActivate: (tab) => invoke("chrome_activate", { tab }),
      chromeAction: (input) => invoke("chrome_action", { input }),
      onOpenTab(listener) {
        browserLinks.add(listener);
        return () => browserLinks.delete(listener);
      },
    },
    connection: {
      get: getConnection,
      setClientName: (name) => changeConnection("connection_set_client_name", { name }, false),
      pairCode: (code, deviceName) => switchConnection("connection_pair_code", { code, deviceName, steps: steps() }),
      switchHost: (hostId) => switchConnection("connection_switch_host", { hostId }),
      renameHost: (hostId, name) => changeConnection("connection_rename_host", { hostId, name }, false),
      reconnectHost: (hostId) => changeConnection("connection_reconnect_host", { hostId }, false),
      forgetHost: (hostId) => switchConnection("connection_forget_host", { hostId }),
      dismissRevokedNotice: () => changeConnection("connection_dismiss_revoked_notice", {}, false),
      onState(listener) {
        connectionListeners.add(listener);
        connectionPoll ??= setInterval(() => { void getConnection().catch(console.warn); }, 2000);
        return () => {
          connectionListeners.delete(listener);
          if (connectionListeners.size === 0) {
            clearInterval(connectionPoll);
            connectionPoll = undefined;
          }
        };
      },
      onPairStep(listener) {
        pairListeners.add(listener);
        return () => pairListeners.delete(listener);
      },
    },
    request: (method, path, body) => invoke<HubResponse>("hub_request", { method, path, body }),
    startEvents() {
      if (started) return;
      started = true;
      void relayLoop(relayEpoch);
    },
    onEvent(listener) {
      events.add(listener);
      return () => events.delete(listener);
    },
    onStatus(listener) {
      statuses.add(listener);
      return () => statuses.delete(listener);
    },
    openPath: (scope, path, withApp, line) =>
      invoke<{ copy: boolean }>("open_path", {
        scope,
        path,
        ...(withApp ? { with: withApp } : {}),
        ...(line !== undefined ? { line } : {}),
      }),
    listOpenApps: () => invoke<{ id: string; label: string }[]>("list_open_apps", {}),
    writeClipboard: (text) => invoke<void>("write_clipboard", { text }),
    setTheme: ({ dark }) => invoke<boolean>("set_theme", { dark }),
    command: (action) => { void invoke("window_command", { action }).catch(console.warn); },
    notify: (notice) => { void invoke("notify", { notice }).catch(console.warn); },
    onNoticeOpen(listener) {
      noticeListeners.add(listener);
      if (!noticesRegistered) {
        noticesRegistered = true;
        const channel = new Channel<string>((id) => noticeListeners.forEach((open) => open(id)));
        void invoke("listen_for_notice", { channel }).catch((error: unknown) => {
          noticesRegistered = false;
          console.warn(error);
        });
      }
      return () => noticeListeners.delete(listener);
    },
    terminalStart(id, connection) {
      const emit = (data: string) => terminals.forEach((listener) => listener(id, data));
      const frames = new Channel<string>(emit);
      const previous = terminalStarts.get(id) ?? Promise.resolve();
      const start = previous.then(() => invoke<void>("terminal_start", { id, connection, frames }))
        .catch(() => emit('{"type":"gone"}'));
      terminalStarts.set(id, start);
    },
    terminalStop(id) {
      const previous = terminalStarts.get(id) ?? Promise.resolve();
      const stop = previous.then(() => invoke<void>("terminal_stop", { id })).catch(() => undefined);
      terminalStarts.set(id, stop);
      void stop.then(() => {
        if (terminalStarts.get(id) === stop) terminalStarts.delete(id);
      });
    },
    onTerminal(listener) {
      terminals.add(listener);
      return () => terminals.delete(listener);
    },
  };
  window.crossagents = bridge;
  document.addEventListener("click", (event) => {
    if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    const target = event.target;
    if (!(target instanceof Element)) return;
    const link = target.closest<HTMLAnchorElement>("a[href][target='_blank']");
    if (!link) return;
    let url: URL;
    try {
      url = new URL(link.href, location.href);
    } catch {
      return;
    }
    if (url.protocol !== "http:" && url.protocol !== "https:") return;
    event.preventDefault();
    void invoke("browser_open_external", { url: url.href }).catch(console.warn);
  });
  ensureUpdateWatch();
}
