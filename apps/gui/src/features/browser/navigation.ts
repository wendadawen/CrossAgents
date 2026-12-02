// Navigation, load/attach waiters, workspace HTML opening, and Chrome bridge toolbar state.

import { useEffect, useState } from "react";
import { api, errorText, scopeKey, scopePath, type FileScope } from "../../api";
import type { BookmarkEntry, ChromeBridgeStatus } from "../../bridge";
import { resolvePath } from "../../fileResolve";
import { getBrowserBridge, isHashOnlyChange } from "../../lib/browserControl";
import type { DockId } from "../../lib/docks";
import { rememberWeb } from "../../paneStore";
import { browserUrl, type NavAction } from "./model";
import {
  mockBrowser,
  openBrowserTab,
  publishPages,
  settlePage,
  type Page,
  type Waiter,
} from "./store";

const LOAD_TIMEOUT_MS = 20_000;
const ATTACH_TIMEOUT_MS = 10_000;
const SPA_PROBE_MS = 450;

const workspaceRoots = new Map<string, string>();

async function rootOf(scope: FileScope): Promise<string> {
  const key = scopeKey(scope);
  const known = workspaceRoots.get(key);
  if (known) return known;
  const tree = await api.filesTree(scope, "", false);
  workspaceRoots.set(key, tree.root);
  return tree.root;
}

/** Opens a local `.html` file in a browser tab, rejecting when unavailable or outside the workspace. */
export async function openBrowserFile(scope: FileScope, path: string, dock?: DockId) {
  const browser = getBrowserBridge();
  if (!browser) throw new Error("这个窗口没有内置浏览器");
  if (browser.scopedFileUrl) {
    const url = await browser.scopedFileUrl(scopePath(scope), path);
    openBrowserTab({ url, dock, title: path.split(/[\\/]/).pop() });
    return;
  }
  const rel = await resolvePath(scope, path);
  if (!rel) throw new Error("文件不存在，或不在这个工作区内");
  const root = (await rootOf(scope)).replace(/[\\/]+$/, "");
  const url = await browser.fileUrl(`${root}/${rel}`);
  openBrowserTab({ url, dock, title: rel.split("/").pop() });
}

export function navigatePage(page: Page, text: string) {
  const url = browserUrl(text);
  if (!url) return;
  const hashOnly = page.wcId !== null && !page.loading && isHashOnlyChange(page.url, url);
  page.problem = null;
  page.url = url;
  page.loading = url !== "about:blank" && !hashOnly;
  rememberWeb(page.tab, url, page.owner);
  if (page.native) {
    void page.native.navigate(url).catch((err: unknown) => {
      page.problem = `打不开这个页面：${errorText(err)}`;
      page.loading = false;
      publishPages();
      settlePage(page, page.problem);
    });
  } else {
    const mock = mockBrowser();
    mock?.navigate(page.tab, { url });
    const shown = mock?.page(page.tab);
    if (shown) {
      page.url = shown.url;
      page.title = shown.title;
    }
    page.loading = false;
    rememberWeb(page.tab, page.url, page.owner);
  }
  publishPages();
}

export function stepPage(
  page: Page,
  action: NavAction,
  opts: { checkHistory?: boolean } = {},
): string | null {
  const checkHistory = opts.checkHistory ?? true;
  if (page.native) {
    if (checkHistory && action === "back" && !page.back) return "没有上一页";
    if (checkHistory && action === "forward" && !page.forward) return "没有下一页";
    page.loading = true;
    page.problem = null;
    page.native.step(action);
    publishPages();
    return null;
  }
  const mock = mockBrowser();
  mock?.navigate(page.tab, action);
  const shown = mock?.page(page.tab);
  if (action === "reload" && shown) {
    page.title = shown.title;
    page.url = shown.url;
  }
  publishPages();
  return null;
}

export function stopPage(page: Page) {
  page.native?.step("stop");
  page.loading = false;
  publishPages();
}

export async function whenLoaded(page: Page): Promise<void> {
  if (!page.native) return;
  if (!page.loading && page.problem) throw new Error(page.problem);
  if (!page.loading && page.wcId !== null) return;
  await new Promise<void>((resolve, reject) => {
    const give = (error: string | null) => {
      clearTimeout(timer);
      page.waiters.delete(waiter);
      if (error) reject(new Error(error));
      else resolve();
    };
    const waiter: Waiter = (error) => {
      if (error) return give(error);
      if (page.loading || page.wcId === null) return;
      give(page.problem);
    };
    const timer = setTimeout(() => {
      page.waiters.delete(waiter);
      reject(new Error(`等了 20 秒还没有加载完：${page.url}`));
    }, LOAD_TIMEOUT_MS);
    page.waiters.add(waiter);
  });
}

export async function whenAttached(page: Page): Promise<number> {
  if (page.wcId !== null) return page.wcId;
  await new Promise<void>((resolve, reject) => {
    const waiter: Waiter = () => {
      if (page.wcId === null) return;
      clearTimeout(timer);
      page.waiters.delete(waiter);
      resolve();
    };
    const timer = setTimeout(() => {
      page.waiters.delete(waiter);
      reject(new Error(`这个标签还没有加载好（等了 10 秒）：${page.url}`));
    }, ATTACH_TIMEOUT_MS);
    page.waiters.add(waiter);
  });
  if (page.wcId === null) throw new Error("这个标签还没有加载好");
  return page.wcId;
}

export async function stepAndWaitPage(page: Page, action: NavAction): Promise<void> {
  if (!page.native || action === "reload") {
    const refused = stepPage(page, action, { checkHistory: false });
    if (refused) throw new Error(refused);
    await whenLoaded(page);
    return;
  }
  let loadEventSeen = false;
  let settleProbe: (() => void) | null = null;
  const off = page.native.subscribeLoadEvent(() => {
    loadEventSeen = true;
    settleProbe?.();
  });
  try {
    const refused = stepPage(page, action, { checkHistory: false });
    if (refused) throw new Error(refused);
    if (!loadEventSeen) {
      await new Promise<void>((resolve) => {
        const timer = setTimeout(done, SPA_PROBE_MS);
        function done() {
          clearTimeout(timer);
          settleProbe = null;
          resolve();
        }
        settleProbe = done;
      });
    }
  } finally {
    off();
  }
  if (loadEventSeen) {
    await whenLoaded(page);
  } else {
    page.loading = false;
    publishPages();
  }
}

/** Subscribes to Chrome bookmarks and live Chrome extension bridge status for the toolbar. */
export function useBrowserToolbarBridge() {
  const [bookmarks, setBookmarks] = useState<BookmarkEntry[]>([]);
  const [chromeState, setChromeState] = useState<ChromeBridgeStatus | null>(null);

  useEffect(() => {
    getBrowserBridge()?.bookmarks?.().then((res) => setBookmarks(res.entries ?? []), () => {});
  }, []);

  useEffect(() => {
    const browser = getBrowserBridge();
    if (!browser?.chromeStatus) return;
    let alive = true;
    const poll = () => {
      browser.chromeStatus!().then(
        (st) => {
          if (alive) setChromeState(st);
        },
        () => {},
      );
    };
    poll();
    const timer = setInterval(poll, 3000);
    return () => {
      alive = false;
      clearInterval(timer);
    };
  }, []);

  return {
    bookmarks,
    chromeState,
    openExternal: (url: string) => void getBrowserBridge()?.openExternal?.(url),
    activateChromeTab: (tab: string) =>
      void getBrowserBridge()?.chromeActivate?.(tab).catch(() => undefined),
    openExtensionFolder: () => void getBrowserBridge()?.openExtensionFolder?.(),
  };
}
