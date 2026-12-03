import { shownTab } from "../../lib/docks";
import { togglePinned, usePinned } from "../../lib/pins";
import { shortcut, shortcutPlatform } from "../../lib/shortcuts";
import { closeTools, toggleTools, useLayout } from "../../state/panes";
import { isTermTab } from "../../state/paneTypes";
import { usePlatform } from "../../platform";
import { terminalsAvailable, toggleTerminal, useTabShows, useTerminalScope } from "../../shell/terminal";
import { useSideSlot } from "./sessionContext";
import type { HeaderExtras, HeaderMenuItem, ViewToggle } from "./types";

export type { HeaderExtras, HeaderMenuItem, ViewToggle };

/**
 * The view switches: the team/round rail toggle (only when the session has a side panel, reachable
 * as docked rail on wide viewports or drawer on narrow) and the unified right ToolColumn toggle
 * stand beside ⋯; the terminal and 置顶 stay in ⋯.
 */
export function useViewItems(pin: string, hasProgress = false): { narrow: boolean; toggles: ViewToggle[]; items: HeaderMenuItem[] } {
  const { state, peek } = useLayout();
  const { right, bottom } = state.docks;
  const platform = usePlatform();
  const float = platform.layout !== "wide";
  const shows = useTabShows();
  const termScope = useTerminalScope();
  const bottomShows = !float && bottom.open && bottom.tabs.some(shows);
  const below = shownTab({ ...bottom, tabs: bottom.tabs.filter(shows) });
  const { hasSide, narrow, open, toggle, railLabel } = useSideSlot();
  const pinned = usePinned().has(pin);
  const toolsOpen = right.open || (float && peek);
  const toggles: ViewToggle[] = [];
  if (hasSide && !(hasProgress && narrow)) {
    const docked = !narrow;
    toggles.push({
      key: "rail",
      tip: docked || open ? `收起${railLabel}` : railLabel,
      icon: "panel",
      on: docked || open,
      onPick: toggle,
    });
  }
  toggles.push({
    key: "tools",
    tip: "工具与浏览器",
    icon: "open",
    on: toolsOpen,
    onPick: toolsOpen ? closeTools : toggleTools,
  });
  const items: HeaderMenuItem[] = [];
  if (terminalsAvailable() && termScope) {
    items.push({
      key: "terminal",
      label: bottomShows ? "收起终端" : "终端",
      shortcut: shortcut(shortcutPlatform, "Ctrl+`", true),
      icon: "terminal",
      onPick: () => toggleTerminal(below && isTermTab(below) ? below : null, bottomShows),
    });
  }
  items.push({
    key: "pin",
    label: pinned ? "取消置顶" : "置顶",
    icon: "pin",
    onPick: () => togglePinned(pin),
  });
  return { narrow, toggles, items };
}
