// Shared page map, listeners, and bridge accessors for built-in browser pages.
import type { BrowserBridge } from "../../browserBridge";
import { getBrowserBridge, type Hold } from "../../lib/browserControl";
import type { WebTab } from "../../state/paneTypes";
import type { NativeWebviewHandle } from "./nativeWebview";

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

export const pages = new Map<string, Page>();
export const listeners = new Set<() => void>();
let view: Page[] = [];

export function publishPages() {
  view = [...pages.values()].sort((a, b) => a.created - b.created);
  listeners.forEach((l) => l());
}

export function getViewSnapshot(): Page[] {
  return view;
}

/** Whether this window has a built-in browser bridge (Tauri desktop or mock preview). */
export const browserAvailable = () => !!getBrowserBridge();

export function mockBrowser(): MockBrowser | undefined {
  const browser = getBrowserBridge() as (BrowserBridge & Partial<MockBrowser>) | undefined;
  return browser && typeof browser.attach === "function" ? (browser as MockBrowser) : undefined;
}

export function settlePage(page: Page, error: string | null) {
  for (const waiter of [...page.waiters]) waiter(error);
}
