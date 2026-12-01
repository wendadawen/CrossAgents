// Pure helpers for the built-in browser: URL normalization, tab/request parsing, history stack,
// and formatting. Zero React, DOM, or window dependencies.

import type { Hold } from "../../lib/browserControl.ts";

/** Message returned to an agent when a person has taken over the tab. */
export const HUMAN_CONTROL = "human_control: 这个标签正由人接管，等人点「交还」后再试";

export type NavAction = "back" | "forward" | "reload";

export type NavHistory = {
  entries: string[];
  index: number;
};

export type BrowserRequest = {
  id: string;
  tool: string;
  input: Record<string, unknown>;
  agent: string;
  agentId: string;
};

export type TabSummary = {
  tab: string;
  url: string;
  title: string;
  controlled_by_human: boolean;
};

const SCHEME_RE = /^(https?|about|crossagents-file|crossagents-preview|file):/i;
const CHROME_TAB_RE = /^chrome:\d+$/;

function tryParseUrl(raw: string): URL | null {
  try {
    return new URL(raw);
  } catch {
    return null;
  }
}

/** Normalizes user/agent URL input: preserves explicit schemes, otherwise prefixes `https://`. */
export function browserUrl(text: string): string | null {
  const trimmed = text.trim();
  if (!trimmed) return null;
  return SCHEME_RE.test(trimmed) ? trimmed : `https://${trimmed}`;
}

/** Formats the value shown in the address bar (blank tabs show an empty input). */
export function addressBarValue(url: string): string {
  return url === "about:blank" ? "" : url;
}

/** Extracts the host (or raw string if unparseable) for compact URL display. */
export function hostLabel(url: string): string {
  const parsed = tryParseUrl(url);
  return parsed?.host || url;
}

/** Returns the tab's display title: explicit page title, else filename/host fallback. */
export function pageName(page: { title: string; url: string }): string {
  const title = page.title.trim();
  if (title) return title;
  if (!page.url || page.url === "about:blank") return "新标签页";
  const parsed = tryParseUrl(page.url);
  if (!parsed) return page.url;
  if (
    parsed.protocol === "crossagents-file:" ||
    parsed.protocol === "crossagents-preview:" ||
    parsed.hostname === "crossagents-preview.localhost"
  ) {
    return decodeURIComponent(parsed.pathname.split("/").pop() || parsed.host);
  }
  return parsed.host || parsed.pathname;
}

/** Whether opening `path` should display a rendered page in the built-in browser. */
export const isHtmlPath = (path: string): boolean => /\.html?$/i.test(path.trim());

/** Whether `url` can be handed off to the system default external browser. */
export const isExternalHttpUrl = (url: string): boolean => /^https?:/i.test(url);

/** Whether `value` targets a Chrome companion extension tab (`chrome`, `chrome:new`, `chrome:<id>`). */
export const isChromeTab = (value: unknown): value is string =>
  typeof value === "string" && (value === "chrome" || value === "chrome:new" || CHROME_TAB_RE.test(value.trim()));

/** Extracts the bare page id from either `web:<id>` or `<id>`, or null when empty. */
export function tabIdFromValue(value: unknown): string | null {
  if (typeof value !== "string" || !value) return null;
  return value.replace(/^web:/, "");
}

/** Validates and extracts a 1-based element ref from agent tool input. */
export function refOf(value: unknown): number {
  const ref = Number(value);
  if (!Number.isInteger(ref) || ref < 1) {
    throw new Error("ref 要是正整数（先 browser_snapshot 拿 ref）");
  }
  return ref;
}

/** Formats a webview load failure consistently for the toolbar alert and tool errors. */
export function formatFailLoadError(errorDescription?: string, errorCode?: number): string {
  const detail = errorDescription || "加载失败";
  return `打不开这个页面：${detail}${errorCode ? `（${errorCode}）` : ""}`;
}

/** Parses a hub `browser.request` event payload into a typed BrowserRequest, or null. */
export function parseBrowserRequest(event: unknown): BrowserRequest | null {
  const e = event as { type?: unknown; data?: unknown } | null | undefined;
  if (e?.type !== "browser.request" || !e.data) return null;
  const d = e.data as { id?: unknown; tool?: unknown; input?: unknown; agent?: { id?: unknown; name?: unknown } };
  if (typeof d.id !== "string" || typeof d.tool !== "string") return null;
  return {
    id: d.id,
    tool: d.tool,
    input: d.input && typeof d.input === "object" ? (d.input as Record<string, unknown>) : {},
    agent: typeof d.agent?.name === "string" ? d.agent.name : "agent",
    agentId: typeof d.agent?.id === "string" ? d.agent.id : "",
  };
}

/** Resolves `browser_open` target URL from either `input.url` or `input.path` via `fileUrl`. */
export async function resolveRequestedUrl(
  input: Record<string, unknown>,
  resolveFileUrl: (path: string) => Promise<string>,
): Promise<string> {
  const raw =
    typeof input.url === "string" && input.url
      ? input.url
      : typeof input.path === "string" && input.path
        ? await resolveFileUrl(input.path)
        : "";
  if (!raw) throw new Error("browser_open 要给 url 或 path");
  return browserUrl(raw) ?? raw;
}

/** Summarizes a browser page for `browser_tabs` tool output. */
export const tabInfoOf = (page: { id: string; url: string; title: string; controller: Hold | null }): TabSummary => ({
  tab: page.id,
  url: page.url,
  title: pageName(page),
  controlled_by_human: page.controller?.kind === "human",
});

/** Creates an empty navigation history stack for a newly created native webview. */
export const createHistory = (): NavHistory => ({ entries: [], index: -1 });

/** Appends a navigated URL to history, truncating forward entries when branching. */
export function pushHistory(history: NavHistory, url: string): NavHistory {
  if (history.entries[history.index] === url) return history;
  const entries = history.entries.slice(0, history.index + 1);
  entries.push(url);
  return { entries, index: entries.length - 1 };
}

/** Advances or rewinds history index for a navigation step action. */
export function stepHistory(
  history: NavHistory,
  action: NavAction | "stop",
): { next: NavHistory; direction: -1 | 0 | 1 } {
  const direction = action === "back" ? -1 : action === "forward" ? 1 : 0;
  if (history.entries.length === 0 || direction === 0) {
    return { next: history, direction };
  }
  const index = Math.max(0, Math.min(history.entries.length - 1, history.index + direction));
  return { next: { ...history, index }, direction };
}

export const canGoBack = (history: NavHistory): boolean => history.index > 0;
export const canGoForward = (history: NavHistory): boolean =>
  history.index >= 0 && history.index < history.entries.length - 1;
