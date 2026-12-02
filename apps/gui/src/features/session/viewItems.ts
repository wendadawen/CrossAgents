import { shownTab } from "../../lib/docks";
import { togglePinned, usePinned } from "../../lib/pins";
import { shortcut, shortcutPlatform } from "../../lib/shortcuts";
import { closeTools, toggleTools, useLayout } from "../../panes";
import { isTermTab } from "../../paneTypes";
import { usePlatform } from "../../platform";
import { toggleRail } from "../../rail";
import { terminalsAvailable, toggleTerminal, useTabShows, useTerminalScope } from "../../terminal";
import { useSideSlot } from "./sessionContext";
import type { HeaderExtras, HeaderMenuItem, ViewToggle } from "./types";

export type { HeaderExtras, HeaderMenuItem, ViewToggle };

/**
 * The view switches: the side (信息栏, or the round beside a team conversation) and the tool
 * column stand beside ⋯ as two icon buttons, lit while open; the terminal and 置顶 stay in ⋯.
 * The side is offered only where it fits (or to fold it away when it shows).
 */
export function useViewItems(pin: string): { narrow: boolean; toggles: ViewToggle[]; items: HeaderMenuItem[] } {
  const { state, peek } = useLayout();
  const { right, bottom } = state.docks;
  const float = usePlatform().layout !== "wide";
  const shows = useTabShows();
  const termScope = useTerminalScope();
  const bottomShows = !float && bottom.open && bottom.tabs.some(shows);
  const below = shownTab({ ...bottom, tabs: bottom.tabs.filter(shows) });
  const { narrow, canShowRail } = useSideSlot();
  const pinned = usePinned().has(pin);
  const toolsOpen = right.open || (float && peek);
  const toggles: ViewToggle[] = [];
  if (!narrow || canShowRail) {
    toggles.push({
      key: "rail",
      tip: !narrow ? "收起详情" : "详情与改动",
      icon: "panel",
      on: !narrow,
      onPick: toggleRail,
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
      sub: `快捷键 ${shortcut(shortcutPlatform, "Ctrl+`", true)}`,
      icon: "terminal",
      onPick: () => toggleTerminal(below && isTermTab(below) ? below : null, bottomShows),
    });
  }
  items.push({
    key: "pin",
    label: pinned ? "取消置顶" : "置顶",
    sub: "放到列表最上面",
    icon: "pin",
    onPick: () => togglePinned(pin),
  });
  return { narrow, toggles, items };
}
