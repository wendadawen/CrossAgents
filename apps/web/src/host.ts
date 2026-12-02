import {
  createBrowserHost,
  type HostCapabilities,
  type NoticePayload,
  type PlatformHost,
  type StoragePort,
  type TransportMode,
} from "../../../packages/core/src/host.ts";

export interface WebHostOptions {
  readonly transport?: Extract<TransportMode, "iroh-wasm" | "direct-https">;
  readonly capabilities?: Partial<HostCapabilities>;
  readonly storage?: StoragePort;
  readonly writeClipboard?: (text: string) => Promise<void>;
  readonly openExternal?: (url: string) => Promise<void>;
  readonly notify?: (notice: NoticePayload) => Promise<void> | void;
}

function webFallbackNotify(notice: NoticePayload): void {
  if (typeof globalThis.Notification === "function" && globalThis.Notification.permission === "granted") {
    new globalThis.Notification(notice.title, { body: notice.body });
  }
}

/**
 * Thin web/PWA `PlatformHost` adapter (`iroh-wasm` transport, Web Push notifications).
 */
export function createWebHost(options: WebHostOptions = {}): PlatformHost {
  return createBrowserHost({
    ...options,
    kind: "web",
    notify: options.notify ?? webFallbackNotify,
  });
}
