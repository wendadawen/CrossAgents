import { shownTab } from "../../lib/docks";
import { useLayout } from "../../state/panes";
import { isTermTab } from "../../state/paneTypes";
import { usePlatform } from "../../platform";
import { terminalsAvailable, toggleTerminal, useTabShows, useTerminalScope } from "../../shell/terminal";
import type { HeaderExtras, HeaderMenuItem } from "./types";

export type { HeaderExtras, HeaderMenuItem };

/** Terminal action in the conversation’s more menu. */
export function useViewItems(): { narrow: boolean; items: HeaderMenuItem[] } {
  const { state } = useLayout();
  const { bottom } = state.docks;
  const platform = usePlatform();
  const float = platform.layout !== "wide";
  const shows = useTabShows();
  const termScope = useTerminalScope();
  const bottomShows = !float && bottom.open && bottom.tabs.some(shows);
  const below = shownTab({ ...bottom, tabs: bottom.tabs.filter(shows) });
  const items: HeaderMenuItem[] = [];
  if (terminalsAvailable() && termScope) {
    items.push({
      key: "terminal",
      label: bottomShows ? "收起终端" : "终端",
      icon: "terminal",
      onPick: () => toggleTerminal(below && isTermTab(below) ? below : null, bottomShows),
    });
  }
  return { narrow: platform.layout === "narrow", items };
}
