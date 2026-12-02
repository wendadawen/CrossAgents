// Pure URL and tab formatting helpers for the built-in browser.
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

/** Formats a webview load failure consistently for the toolbar alert and tool errors. */
export function formatFailLoadError(errorDescription?: string, errorCode?: number): string {
  const detail = errorDescription || "加载失败";
  return `打不开这个页面：${detail}${errorCode ? `（${errorCode}）` : ""}`;
}
