// Page store and lifecycle for built-in browser tabs (`web:<id>`). Pages live outside React
// so dock switches or re-renders never tear down native child webviews.

import { useSyncExternalStore } from "react";
import type { BrowserBridge } from "../../bridge";
import {
  getBrowserBridge,
  getNativeBrowser,
  holdAfterRequest,
  holdLapsed,
  type Hold,
} from "../../lib/browserControl";
import { ownedBy, refusal } from "../../lib/browserTabs";
import { dockOf, type DockId } from "../../lib/docks";
import { docksNow, rememberWeb, viewerNow } from "../../state/paneStore";
import { isWebTab, webTab, type WebTab } from "../../state/paneTypes";
import { placeTab, shutTab } from "../../state/paneTabs";
import { browserUrl, formatFailLoadError, pageName, tabIdFromValue } from "./model";
import { createNativeWebview, type NativeWebviewHandle } from "./nativeWebview";

export type Waiter = (error: string | null) => void;

export type MockBrowser = BrowserBridge & {
  attach(tab: WebTab, url: string): number;
  page(tab: WebTab): { url: string; title: string; lines: string[] } | undefined;
  navigate(tab: WebTab, action: "back" | "forward" | "reload" | { url: string }): void;
  close(tab: WebTab): void;
};

export type Page = {
  id: string;
  tab: WebTab;
  owner: string;
  wcId: number | null;
  url: string;
  title: string;
  loading: boolean;
  back: boolean;
  forward: boolean;
  problem: string | null;
  controller: Hold | null;
  waiters: Set<Waiter>;
  native: NativeWebviewHandle | null;
  created: number;
  focusBar: boolean;
};

const pages = new Map<string, Page>();
const listeners = new Set<() => void>();
const holdTimers = new Map<string, ReturnType<typeof setTimeout>>();
let view: Page[] = [];
let nextId = 0;

export function publishPages() {
  view = [...pages.values()].sort((a, b) => a.created - b.created);
  listeners.forEach((l) => l());
}

const subscribe = (l: () => void) => {
  listeners.add(l);
  return () => listeners.delete(l);
};

export const usePages = () => useSyncExternalStore(subscribe, () => view);
export const usePage = (tab: WebTab) => usePages().find((p) => p.tab === tab);

/** Whether this window has a built-in browser bridge (Tauri desktop or mock preview). */
export const browserAvailable = () => !!getBrowserBridge();

export function mockBrowser(): MockBrowser | undefined {
  const browser = getBrowserBridge() as (BrowserBridge & Partial<MockBrowser>) | undefined;
  return browser && typeof browser.attach === "function" ? (browser as MockBrowser) : undefined;
}

export function useBrowserLabel(): (tab: WebTab) => string {
  const all = usePages();
  return (tab) => {
    const page = all.find((p) => p.tab === tab);
    return page ? pageName(page) : "网页";
  };
}

export function settlePage(page: Page, error: string | null) {
  for (const waiter of [...page.waiters]) waiter(error);
}

function updateUrl(page: Page, url: string | undefined) {
  if (!url || url === page.url) return;
  page.url = url;
  rememberWeb(page.tab, url, page.owner);
}

function clearHoldTimer(page: Page) {
  const timer = holdTimers.get(page.id);
  if (timer) clearTimeout(timer);
  holdTimers.delete(page.id);
}

function setHold(page: Page, hold: Hold | null) {
  page.controller = hold;
  clearHoldTimer(page);
  if (hold?.kind === "agent") {
    holdTimers.set(
      page.id,
      setTimeout(() => {
        holdTimers.delete(page.id);
        if (!holdLapsed(page.controller, Date.now())) return;
        page.controller = null;
        publishPages();
      }, Math.max(0, hold.until - Date.now())),
    );
  }
  publishPages();
}

export const noteAgentRequest = (page: Page, agent: string) =>
  setHold(page, holdAfterRequest(page.controller, agent, Date.now()));
export const takeOverPage = (page: Page) => setHold(page, { kind: "human" });
export const handBackPage = (page: Page) => setHold(page, null);

function createPage(id: string, url: string, owner: string, title?: string): Page {
  const page: Page = {
    id,
    tab: webTab(id),
    owner,
    wcId: null,
    url,
    title: title ?? "",
    loading: !!url && url !== "about:blank",
    back: false,
    forward: false,
    problem: null,
    controller: null,
    waiters: new Set(),
    native: null,
    created: ++nextId,
    focusBar: false,
  };
  pages.set(id, page);

  const mock = mockBrowser();
  const nativeBridge = !mock ? getNativeBrowser() : undefined;
  if (mock) {
    page.wcId = mock.attach(page.tab, url);
    const shown = mock.page(page.tab);
    if (shown) {
      page.url = shown.url;
      page.title = shown.title;
    }
    page.loading = false;
  } else if (nativeBridge) {
    page.native = createNativeWebview(nativeBridge, page.created, url, {
      onStarted() {
        page.loading = true;
        page.problem = null;
        publishPages();
      },
      onFinished(state) {
        page.wcId = state.id;
        page.loading = false;
        page.back = state.back;
        page.forward = state.forward;
        updateUrl(page, state.url);
        publishPages();
        settlePage(page, null);
      },
      onTitle(nextTitle) {
        if (nextTitle === page.title) return;
        page.title = nextTitle;
        publishPages();
      },
      onError(message) {
        page.loading = false;
        page.problem = formatFailLoadError(message);
        publishPages();
        settlePage(page, page.problem);
      },
    });
  }

  rememberWeb(page.tab, page.url, page.owner);
  publishPages();
  return page;
}

export function disposePage(page: Page) {
  clearHoldTimer(page);
  page.native?.dispose();
  pages.delete(page.id);
  mockBrowser()?.close(page.tab);
}

export function adoptTab(tab: WebTab, url: string, owner: string): Page {
  const id = tab.slice("web:".length);
  return pages.get(id) ?? createPage(id, url, owner);
}

export function syncClosedTabs(liveTabs: ReadonlySet<string>) {
  for (const page of [...pages.values()]) {
    if (!liveTabs.has(page.tab)) disposePage(page);
  }
}

export const isPageLive = (page: Page): boolean => pages.get(page.id) === page;

export function getPage(value: unknown): Page | undefined {
  const id = tabIdFromValue(value);
  return id ? pages.get(id) : undefined;
}

export const listOwnedPages = (agentId: string): Page[] =>
  [...pages.values()].filter((p) => ownedBy(p.owner, agentId));

export function mustOwnedPage(value: unknown, tool: string, agentId: string): Page {
  const page = getPage(value);
  if (page) {
    const no = refusal(page.owner, agentId);
    if (no) throw new Error(no);
    return page;
  }
  const known = listOwnedPages(agentId).map((p) => p.id).join("、");
  throw new Error(`${tool} 要一个已有的 tab（${value ? `没有 ${String(value)}` : "没给"}）；现在的标签：${known || "没有"}`);
}

function homeDock(): DockId {
  const docks = docksNow();
  const known = [...docks.right.tabs, ...docks.bottom.tabs].find(isWebTab);
  return (known && dockOf(docks, known)) || "right";
}

export function openBrowserTab(
  opts: { url?: string; dock?: DockId; title?: string; focusBar?: boolean; owner?: string } = {},
): Page {
  const owner = opts.owner ?? viewerNow();
  if (!owner) throw new Error("没有打开的对话，浏览器标签没有归属");
  const page = createPage(crypto.randomUUID().slice(0, 8), opts.url ?? "about:blank", owner, opts.title);
  page.focusBar = !!opts.focusBar;
  placeTab(page.tab, opts.dock ?? homeDock());
  return page;
}

export const newBrowserTab = (dock: DockId) => openBrowserTab({ dock, focusBar: true });

export const openBrowserUrl = (url: string, dock?: DockId) => {
  if (viewerNow()) openBrowserTab({ url: browserUrl(url) ?? url, dock });
};

export function closeBrowserTab(tab: WebTab) {
  const page = getPage(tab);
  if (page) disposePage(page);
  shutTab(tab);
  publishPages();
}
