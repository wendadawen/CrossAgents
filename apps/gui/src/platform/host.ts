import { createDesktopHost } from "../../../../apps/desktop/src/host.ts";
import { createMobileHost } from "../../../../apps/mobile/src/host.ts";
import { createWebHost } from "../../../../apps/web/src/host.ts";
import type { HostKind, PlatformHost } from "../../../../packages/core/src/host.ts";
import { getTarget, type Target } from "./target.ts";

/** Resolves the active `PlatformHost` adapter for a build target or `HostKind`. */
export function resolvePlatformHost(target: Target | HostKind = getTarget()): PlatformHost {
  switch (target) {
    case "android":
    case "mobile":
      return createMobileHost();
    case "web":
      return createWebHost();
    case "desktop":
      return createDesktopHost();
  }
}

/** Active host adapter for the current build target (`desktop` | `android` | `web`). */
export const activeHost: PlatformHost = resolvePlatformHost();
