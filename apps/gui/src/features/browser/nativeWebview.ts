// Direct controller around Tauri's native child webview (`window.crossagents.nativeBrowser`),
// handling bounds syncing, navigation history, and SPA load probing.

import type { NativeBrowser } from "../../browserBridge";
import {
  canGoBack,
  canGoForward,
  createHistory,
  pushHistory,
  stepHistory,
  type NavAction,
  type NavHistory,
} from "./historyModel.ts";

/** Neutral thin scrollbar injected once after the webview finishes its first load. */
const PAGE_SCROLLBAR = `
::-webkit-scrollbar { width: 10px; height: 10px; }
::-webkit-scrollbar-button { display: none; }
::-webkit-scrollbar-track, ::-webkit-scrollbar-corner { background: transparent; }
::-webkit-scrollbar-thumb { background: rgba(128, 128, 128, 0.35); border-radius: 999px; border: 3px solid transparent; background-clip: padding-box; min-height: 32px; }
::-webkit-scrollbar-thumb:hover { background-color: rgba(128, 128, 128, 0.6); }
`;

export type WebviewFinished = {
  id: string;
  url: string;
  back: boolean;
  forward: boolean;
  firstReady: boolean;
};

export type NativeWebviewCallbacks = {
  onOpen(url: string): void;
  onStarted(): void;
  onFinished(state: WebviewFinished): void;
  onTitle(title: string): void;
  onError(message: string): void;
};

export type NativeWebviewHandle = {
  navigate(url: string): Promise<void>;
  step(action: NavAction | "stop"): void;
  attach(host: HTMLElement, mayShow: () => boolean): () => void;
  subscribeLoadEvent(listener: () => void): () => void;
  dispose(): Promise<void>;
};

const toMessage = (err: unknown): string => (err instanceof Error ? err.message : String(err));

const ATTR_FILTER = ["class", "style", "open", "hidden"];

/**
 * Attaches scoped mutation observers to the browser host container and top-level overlay roots
 * (never whole-body `subtree: true` on `document.body`, which triggers layout reflows on every
 * streaming chat token).
 */
export function observeWebviewOcclusion(
  host: { parentElement?: Node | null } & Node,
  observer: Pick<MutationObserver, "observe">,
  doc: { body?: Node | null; getElementById?(id: string): Node | null } = document,
) {
  observer.observe(host, { attributes: true, attributeFilter: ATTR_FILTER });
  if (host.parentElement) {
    observer.observe(host.parentElement, { childList: true, attributes: true, attributeFilter: ATTR_FILTER });
  }
  if (doc.body) {
    observer.observe(doc.body, { childList: true, subtree: false });
  }
  const appRoot = doc.getElementById?.("root");
  if (appRoot) {
    observer.observe(appRoot, { childList: true, subtree: false });
  }
}

export function createNativeWebview(
  native: NativeBrowser,
  id: string,
  hostId: string,
  initialUrl: string,
  callbacks: NativeWebviewCallbacks,
): NativeWebviewHandle {
  let disposed = false;
  let history: NavHistory = createHistory();
  let direction: -1 | 0 | 1 = 0;
  let styled = false;
  let attachment = 0;
  const loadListeners = new Set<() => void>();

  const notifyLoadEvent = () => {
    for (const listener of [...loadListeners]) listener();
  };

  const fail = (err: unknown) => {
    if (disposed) return;
    notifyLoadEvent();
    callbacks.onError(toMessage(err));
  };

  const ready = native.create(id, hostId, initialUrl, (event) => {
    if (disposed) return;
    if (event.kind === "open") {
      callbacks.onOpen(event.url);
      return;
    }
    if (event.kind === "title") {
      callbacks.onTitle(event.title);
      return;
    }
    if (event.kind === "started") {
      notifyLoadEvent();
      callbacks.onStarted();
      return;
    }
    if (event.kind === "finished") {
      const firstReady = history.index < 0;
      if (direction === 0) {
        history = pushHistory(history, event.url);
      }
      direction = 0;
      if (!styled) {
        styled = true;
        void ready.then(() => { if (!disposed) return native.style(id, PAGE_SCROLLBAR); }).catch(() => undefined);
      }
      notifyLoadEvent();
      callbacks.onFinished({
        id,
        url: event.url,
        back: canGoBack(history),
        forward: canGoForward(history),
        firstReady,
      });
    }
  });
  void ready.catch(fail);

  const whileOpen = <T,>(action: () => Promise<T>) => ready.then(() => {
    if (disposed) throw new Error("浏览器标签已关闭");
    return action();
  });

  return {
    navigate: (url: string) => whileOpen(() => native.navigate(id, url)),
    step(action: NavAction | "stop") {
      const stepped = stepHistory(history, action);
      history = stepped.next;
      direction = stepped.direction;
      void whileOpen(() => native.step(id, action)).catch(fail);
    },
    subscribeLoadEvent(listener: () => void) {
      loadListeners.add(listener);
      return () => loadListeners.delete(listener);
    },
    attach(host: HTMLElement, mayShow: () => boolean) {
      const generation = ++attachment;
      let active = true;
      let pending = 0;
      let previous = "";
      const send = (bounds: Parameters<NativeBrowser["bounds"]>[1]) => {
        const key = JSON.stringify(bounds);
        if (key === previous) return;
        previous = key;
        void ready
          .then(() => {
            if (!disposed && generation === attachment && (active || bounds === null)) return native.bounds(id, bounds && !mayShow() ? null : bounds);
          })
          .catch(() => undefined);
      };
      const measure = () => {
        pending = 0;
        if (!active) return;
        const rect = host.getBoundingClientRect();
        const visible =
          mayShow() && rect.width > 2 &&
          rect.height > 2 &&
          host.contains(document.elementFromPoint(rect.left + rect.width / 2, rect.top + rect.height / 2));
        if (!visible || rect.left < 0 || rect.top < 0) send(null);
        else {
          send({
            x: Math.round(rect.left),
            y: Math.round(rect.top),
            width: Math.round(rect.width),
            height: Math.round(rect.height),
          });
        }
      };
      const schedule = () => {
        if (!pending) pending = requestAnimationFrame(measure);
      };
      const resize = new ResizeObserver(schedule);
      resize.observe(host);
      const mutations = new MutationObserver(schedule);
      observeWebviewOcclusion(host, mutations);
      window.addEventListener("resize", schedule);
      // Capture-phase scroll fires for every scroller on the page: only those moving the host matter.
      const onScroll = (e: Event) => {
        if (e.target instanceof Node && e.target.contains(host) && host.offsetParent !== null) schedule();
      };
      window.addEventListener("scroll", onScroll, true);
      schedule();
      return () => {
        active = false;
        resize.disconnect();
        mutations.disconnect();
        window.removeEventListener("resize", schedule);
        window.removeEventListener("scroll", onScroll, true);
        cancelAnimationFrame(pending);
        pending = 0;
        send(null);
      };
    },
    dispose() {
      disposed = true;
      loadListeners.clear();
      return ready.then(() => native.close(id), () => undefined);
    },
  };
}
