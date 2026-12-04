export type BrowserConsoleEntry = { level: string; text: string; ts: number };

type BookmarkLink = { kind: "url"; id: string; name: string; url: string };
type BookmarkFolder = { kind: "folder"; id: string; name: string; children: BookmarkLink[] };
export type BookmarkEntry = BookmarkLink | BookmarkFolder;

type ChromeTabInfo = {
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

type BrowserScrollResult = {
  ok: true;
  scroll_y?: number;
  max_scroll_y?: number;
  at_top?: boolean;
  at_bottom?: boolean;
};

type BrowserProbeResult = {
  matched: boolean;
  url: string;
  title: string;
  readyState?: string;
};

export type BrowserBridge = {
  snapshot(wcId: string, opts?: { selector?: string; maxChars?: number }): Promise<{ text: string; url: string; title: string }>;
  click(wcId: string, ref: number): Promise<{ ok: true }>;
  type(wcId: string, ref: number, text: string, submit?: boolean, clear?: boolean): Promise<{ ok: true }>;
  select(wcId: string, ref: number, value: string): Promise<{ ok: true; selected_value: string; selected_label: string }>;
  press(wcId: string, key: string): Promise<{ ok: true }>;
  scroll(wcId: string, dy: number, ref?: number): Promise<BrowserScrollResult>;
  probe(wcId: string, cond: { text?: string; textGone?: string; selector?: string; url?: string }): Promise<BrowserProbeResult>;
  screenshot(wcId: string): Promise<{ base64: string; mime: "image/png" }>;
  console(wcId: string): Promise<BrowserConsoleEntry[]>;
  scopedFileUrl?(scope: string, path: string): Promise<string>;
  bookmarks?(): Promise<{ source: string | null; entries: BookmarkEntry[] }>;
  openExternal?(url: string): Promise<{ ok: true }>;
  chromeStatus?(): Promise<ChromeBridgeStatus>;
  chromeAction?(payload: Record<string, unknown>): Promise<unknown>;
  chromeActivate?(tab: string): Promise<{ ok: true }>;
  openExtensionFolder?(): Promise<{ dir: string }>;
};

export type NativeBrowserEvent =
  | { kind: "started" | "finished"; url: string }
  | { kind: "title"; title: string }
  | { kind: "open"; url: string };

export type NativeBrowser = {
  create(id: string, hostId: string, url: string, onEvent: (event: NativeBrowserEvent) => void): Promise<void>;
  bounds(id: string, bounds: { x: number; y: number; width: number; height: number } | null): Promise<void>;
  navigate(id: string, url: string): Promise<void>;
  step(id: string, action: "back" | "forward" | "reload" | "stop"): Promise<void>;
  style(id: string, css: string): Promise<void>;
  close(id: string): Promise<void>;
};
