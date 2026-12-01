import type { ReactNode } from "react";
import type { HostKind } from "../../core/src/host.ts";

export type ShellLayoutMode = "wide" | "medium" | "narrow";

/**
 * Canonical multi-platform shell slot contract shared across Desktop, Mobile, and Web.
 * All target shells compose the same feature tree through these slots rather than forking views.
 */
export interface ShellSlotsProps {
  readonly hostKind?: HostKind;
  readonly layoutMode: ShellLayoutMode;
  readonly banners?: ReactNode;
  readonly sidebar: ReactNode;
  readonly main: ReactNode;
  readonly inspector?: ReactNode;
  readonly floatingAction?: ReactNode;
}

/**
 * Pure React layout boundary marking the shared multi-platform shell composition surface.
 */
export function ShellSlotBoundary({
  hostKind,
  layoutMode,
  banners,
  sidebar,
  main,
  inspector,
  floatingAction,
}: ShellSlotsProps) {
  return (
    <div data-shell-host={hostKind} data-shell-layout={layoutMode}>
      {banners}
      {sidebar}
      {main}
      {inspector}
      {floatingAction}
    </div>
  );
}
