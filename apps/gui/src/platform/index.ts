// The platform adapter. Components ask what the shell looks
// like and what the build can do; they never ask which build it is.

import { getCapabilities, type Can } from "./capabilities.ts";
import { getInputMode, prefersReducedMotion, useInputMode, type InputMode } from "./input.ts";
import { getLayout, useLayout, type Layout } from "./layout.ts";

export type Platform = { layout: Layout; input: InputMode; can: Can; reducedMotion: boolean };

export function usePlatform(): Platform {
  return { layout: useLayout(), input: useInputMode(), can: getCapabilities(), reducedMotion: prefersReducedMotion() };
}

/** For code outside React (the back stack, a keyboard handler). */
export function getPlatform(): Platform {
  return { layout: getLayout(), input: getInputMode(), can: getCapabilities(), reducedMotion: prefersReducedMotion() };
}

export { BP_NARROW, BP_OVERLAY_PANEL } from "./breakpoints.ts";
export { activeHost, resolvePlatformHost } from "./host.ts";
export { registerShellRoot } from "./layout.ts";
export type { Layout } from "./layout.ts";
export type { InputMode } from "./input.ts";
export type { Can } from "./capabilities.ts";
export type { HostCapabilities, HostKind, PlatformHost, TransportMode } from "../../../../packages/core/src/host.ts";
