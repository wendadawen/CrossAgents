// Context tools follow the conversation route, with draggable docks and one floating tab row.

import { useEffect } from "react";
import { useToolViewer } from "./useToolViewer";
import { visibleTabs } from "../lib/browserTabs";
import { shownTab, type Dock, type DockId } from "../lib/docks";
import { setViewer, webOwner } from "../state/paneStore";
import { closeBottom, useLayout } from "../state/panes";
import { isPaneKind, paneLabel } from "../state/paneKinds";
import { isWebTab, type TabId } from "../state/paneTypes";
import { usePlatform } from "../platform";
import { ToolDockBody } from "./ToolPaneBody";
import { TabRow } from "./tabs";
import { useTabShows } from "./terminal";
import { Icon } from "../ui";
import tc from "./ToolColumn.module.css";

/** The panel covers the conversation (medium) or is a page of its own (narrow) instead of sitting beside it. */
export function useToolsFloat() {
  return usePlatform().layout !== "wide";
}

/**
 * `dock`: which dock this is. `follow`: the conversation the tabs follow (session routes).
 * `run`: the routed round. `onClose` folds the right dock.
 */
export function ToolColumn({ dock, follow, run, onClose }: { dock: DockId; follow?: string; run?: string; onClose: () => void }) {
  const { state, floatTab } = useLayout();
  const narrow = useToolsFloat();
  const { right, bottom } = state.docks;
  // Floating, there is one row: the bottom dock's tabs follow the right dock's.
  const all: Dock<TabId> = narrow ? { tabs: [...right.tabs, ...bottom.tabs], active: floatTab ?? right.active, open: true } : state.docks[dock];
  // Another project's terminals keep their place in the row, out of sight.
  const shows = useTabShows();
  // A browser tab is only in the toolbar of the conversation it belongs to (lib/browserTabs.ts).
  const viewer = useToolViewer(follow);
  useEffect(() => setViewer(viewer), [viewer]);
  const mine = visibleTabs(all.tabs, viewer, (t) => (isWebTab(t) ? webOwner(t) : undefined));
  const shown = { ...all, tabs: mine.filter(shows) };
  const kind = shownTab(shown);
  return (
    <div className={`tool-column ${narrow ? "narrow" : ""}`} data-tabdock={dock}>
      <section className={tc.toolPane} aria-label={kind && isPaneKind(kind) ? paneLabel(kind) : undefined}>
        <header className="tool-head">
          <TabRow dock={dock} tabs={shown.tabs} active={kind} narrow={narrow} />
          {dock === "right" ? (
            <button className="ghost icon" onClick={onClose} title="收起工具列" aria-label="收起工具列">
              <Icon name="panel" size={15} />
            </button>
          ) : (
            <button className="ghost icon" onClick={closeBottom} title="收起下方面板" aria-label="收起下方面板">
              <Icon name="chevron" size={15} />
            </button>
          )}
        </header>
        {kind && <ToolDockBody kind={kind} dock={dock} follow={follow} routeRun={run} />}
      </section>
    </div>
  );
}
