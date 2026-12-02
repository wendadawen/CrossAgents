import {
  createBrowserHost,
  type HostCapabilities,
  type NoticePayload,
  type PlatformHost,
  type StoragePort,
  type TransportMode,
} from "../../../packages/core/src/host.ts";

export interface DesktopHostOptions {
  readonly transport?: Extract<TransportMode, "local-hub" | "iroh-quic" | "direct-https">;
  readonly capabilities?: Partial<HostCapabilities>;
  readonly storage?: StoragePort;
  readonly writeClipboard?: (text: string) => Promise<void>;
  readonly openExternal?: (url: string) => Promise<void>;
  readonly openPath?: (scope: string, path: string, withApp?: string, line?: number) => Promise<{ copy: boolean }>;
  readonly listOpenApps?: () => Promise<{ id: string; label: string }[]>;
  readonly notify?: (notice: NoticePayload) => Promise<void> | void;
}

/**
 * Thin desktop `PlatformHost` adapter (Tauri local hub + direct/iroh tunnel, native paths,
 * desktop notifications, window/titlebar controls).
 */
export function createDesktopHost(options: DesktopHostOptions = {}): PlatformHost {
  return createBrowserHost({ ...options, kind: "desktop" });
}
