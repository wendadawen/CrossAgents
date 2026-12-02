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
  snapshot(wcId: number, opts?: { selector?: string; maxChars?: number }): Promise<{ text: string; url: string; title: string }>;
  click(wcId: number, ref: number): Promise<{ ok: true }>;
  type(wcId: number, ref: number, text: string, submit?: boolean, clear?: boolean): Promise<{ ok: true }>;
  select(wcId: number, ref: number, value: string): Promise<{ ok: true; selected_value: string; selected_label: string }>;
  press(wcId: number, key: string): Promise<{ ok: true }>;
  scroll(wcId: number, dy: number, ref?: number): Promise<BrowserScrollResult>;
  probe(wcId: number, cond: { text?: string; textGone?: string; selector?: string; url?: string }): Promise<BrowserProbeResult>;
  screenshot(wcId: number): Promise<{ base64: string; mime: "image/png" }>;
  console(wcId: number): Promise<BrowserConsoleEntry[]>;
  scopedFileUrl?(scope: string, path: string): Promise<string>;
  onOpenTab(listener: (url: string) => void): () => void;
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
  create(id: number, url: string, onEvent: (event: NativeBrowserEvent) => void): Promise<void>;
  bounds(id: number, bounds: { x: number; y: number; width: number; height: number } | null): Promise<void>;
  navigate(id: number, url: string): Promise<void>;
  step(id: number, action: "back" | "forward" | "reload" | "stop"): Promise<void>;
  style(id: number, css: string): Promise<void>;
  close(id: number): Promise<void>;
};
