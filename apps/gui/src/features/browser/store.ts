// Page store and hold/lifecycle helpers for built-in browser tabs (`web:<id>`).
import { useSyncExternalStore } from "react";
import { getNativeBrowser, holdAfterRequest, holdLapsed, type Hold } from "../../lib/browserControl";
import { rememberWeb } from "../../state/paneStore";
import { webTab, type WebTab } from "../../state/paneTypes";
import { formatFailLoadError, pageName } from "./model";
import { createNativeWebview } from "./nativeWebview";
import {
  browserAvailable,
  getViewSnapshot,
  listeners,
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
export const usePage = (tab: WebTab) => usePages().find((p) => p.tab === tab);

export function useBrowserLabel(): (tab: WebTab) => string {
  const all = usePages();
  return (tab) => {
    const page = all.find((p) => p.tab === tab);
    return page ? pageName(page) : "网页";
  };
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

export function createPage(id: string, url: string, owner: string, title?: string): Page {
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
