// Page store and hold/lifecycle helpers for built-in browser tabs (`web:<id>`).
import { useSyncExternalStore } from "react";
import { getNativeBrowser, holdAfterRequest, holdLapsed, type Hold } from "../../lib/browserControl";
import { updateWeb, ownsWeb } from "../../state/paneStore";
import type { BrowserOwner } from "../../lib/browserTabs";
import { webTab, type WebTab } from "../../state/paneTypes";
import { formatFailLoadError, pageName } from "./model";
import { createNativeWebview } from "./nativeWebview";
import {
  browserAvailable,
  getViewSnapshot,
  listeners,
  isPageLive,
  mockBrowser,
  pages,
  publishPages,
  settlePage,
  type MockBrowser,
  type Page,
  type Waiter,
} from "./pageState";

export type { MockBrowser, Page, Waiter };
export { browserAvailable, mockBrowser, publishPages, settlePage };

const holdTimers = new Map<string, ReturnType<typeof setTimeout>>();
let nextId = 0;

const subscribe = (l: () => void) => {
  listeners.add(l);
  return () => listeners.delete(l);
};

const usePages = () => useSyncExternalStore(subscribe, getViewSnapshot);
export const usePage = (tab: WebTab) => usePages().find((p) => p.tab === tab && isPageLive(p));

export function useBrowserLabel(): (tab: WebTab) => string {
  const all = usePages();
  return (tab) => {
    const page = all.find((p) => p.tab === tab && isPageLive(p));
    return page ? pageName(page) : "网页";
  };
}

function updateUrl(page: Page, url: string | undefined) {
  if (!url || url === page.url) return;
  page.url = url;
  updateWeb(page.tab, url, page.owner);
}

function clearHoldTimer(page: Page) {
  const timer = holdTimers.get(page.id);
  if (timer) clearTimeout(timer);
  holdTimers.delete(page.id);
}

function setHold(page: Page, hold: Hold | null) {
  if (!isPageLive(page)) return;
  page.controller = hold;
  clearHoldTimer(page);
  if (hold?.kind === "agent") {
    holdTimers.set(
      page.id,
      setTimeout(() => {
        holdTimers.delete(page.id);
        if (!isPageLive(page) || !holdLapsed(page.controller, Date.now())) return;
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

export function createPage(id: string, url: string, owner: BrowserOwner, onOpen: (page: Page, url: string) => void, title?: string): Page {
  if (!ownsWeb(webTab(id), owner)) throw new Error("浏览器标签归属已失效");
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
    page.native = createNativeWebview(nativeBridge, crypto.randomUUID(), owner.scope.hostId, url, {
      onOpen(url) {
        if (isPageLive(page)) onOpen(page, url);
      },
      onStarted() {
        if (!isPageLive(page)) return;
        page.loading = true;
        page.problem = null;
        publishPages();
      },
      onFinished(state) {
        if (!isPageLive(page)) return;
        page.wcId = state.id;
        page.loading = false;
        page.back = state.back;
        page.forward = state.forward;
        updateUrl(page, state.url);
        publishPages();
        settlePage(page, null);
      },
      onTitle(nextTitle) {
        if (!isPageLive(page)) return;
        if (nextTitle === page.title) return;
        page.title = nextTitle;
        publishPages();
      },
      onError(message) {
        if (!isPageLive(page)) return;
        page.loading = false;
        page.problem = formatFailLoadError(message);
        publishPages();
        settlePage(page, page.problem);
      },
    });
  }

  updateWeb(page.tab, page.url, page.owner);
  publishPages();
  return page;
}

export async function disposePage(page: Page) {
  if (pages.get(page.id) !== page) return;
  pages.delete(page.id);
  clearHoldTimer(page);
  settlePage(page, "浏览器标签已关闭");
  const closed = page.native?.dispose();
  mockBrowser()?.close(page.tab);
  publishPages();
  await closed;
}
