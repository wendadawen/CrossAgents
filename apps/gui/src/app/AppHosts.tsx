import { FileViewerHost } from "../features/files";
import { BrowserHost } from "../shell/browserDock";
import { TabDragLayer } from "../shell/tabs";
import { TerminalHydrate, TerminalProblem, TerminalScope } from "../shell/terminal";
import { TitleTipLayer } from "../shell/TitleTip";

/** Page-level global host portals mounted once inside AppShell. */
export function AppHosts({ tools, desktop }: { tools?: { follow?: string; run?: string } | null; desktop?: boolean }) {
  return (
    <>
      <FileViewerHost />
      <TabDragLayer />
      <TerminalHydrate />
      {tools && <TerminalScope follow={tools.follow} run={tools.run} />}
      <TerminalProblem />
      <BrowserHost />
      {desktop && <TitleTipLayer />}
    </>
  );
}
