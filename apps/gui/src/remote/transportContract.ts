import type {
  ActiveLinkKind,
  LinkStatus,
  RelayDiagItem,
  WebRtcInfo,
} from "./types.ts";

export type { ActiveLinkKind, LinkStatus, RelayDiagItem, WebRtcInfo };

export type HttpMethod = "GET" | "POST" | "PUT" | "PATCH" | "DELETE";

export interface HttpReply {
  status: number;
  body: string;
}

export interface EventHandle {
  cancel(): void;
}

export class TransportError extends Error {
  code: "relay_unreachable" | "hub_offline" | "unauthorized" | "http" | "transport" | "bad_config" | "cancelled";
  status: number;

  constructor(
    code: TransportError["code"],
    message: string,
    status = 0,
  ) {
    super(message);
    this.code = code;
    this.status = status;
  }
}

export interface HubTransport {
  readonly mode: "iroh" | "direct";
  readonly connectedRelay?: string;
  readonly linkStatus?: LinkStatus;
  onLinkStatusChange?(cb: (status: LinkStatus) => void): () => void;
  onClosed?(cb: () => void): () => void;
  retryP2p?(): Promise<void>;
  pingP2p?(timeoutMs?: number): Promise<number | null>;
  wakeCheck?(): Promise<"alive" | "dead">;
  request(method: HttpMethod, path: string, body?: unknown): Promise<HttpReply>;
  subscribeEvents(
    since: number | undefined,
    onEvent: (rawJson: string) => void,
    onError: (err: TransportError) => void,
  ): Promise<EventHandle>;
  isClosed(): boolean;
  close(): Promise<void>;
}

export function detectClientOs(): string {
  const ua = navigator.userAgent || "";
  if (/iPhone|iPad|iPod/i.test(ua)) return "ios";
  if (/Android/i.test(ua)) return "android";
  if (/Mac/i.test(ua)) return "macos";
  if (/Windows/i.test(ua)) return "windows";
  return "web";
}
