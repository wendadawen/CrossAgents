import {
  createBrowserHost,
  type HostCapabilities,
  type NoticePayload,
  type PlatformHost,
  type StoragePort,
  type TransportMode,
} from "../../../packages/core/src/host.ts";

export interface MobileHostOptions {
  readonly transport?: Extract<TransportMode, "iroh-quic" | "direct-https">;
  readonly capabilities?: Partial<HostCapabilities>;
  readonly storage?: StoragePort;
  readonly writeClipboard?: (text: string) => Promise<void>;
  readonly openExternal?: (url: string) => Promise<void>;
  readonly notify?: (notice: NoticePayload) => Promise<void> | void;
}

/**
 * Thin mobile `PlatformHost` adapter (Android WebView/native bridge pairing, remote hub transport).
 */
export function createMobileHost(options: MobileHostOptions = {}): PlatformHost {
  return createBrowserHost({ ...options, kind: "mobile" });
}
