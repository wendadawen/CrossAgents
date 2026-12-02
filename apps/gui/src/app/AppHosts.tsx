import { FileViewerHost } from "../features/files";
import { BrowserHost } from "../features/browser";
import { TabDragLayer } from "../shell/tabs";
import { TerminalHydrate } from "../shell/terminal";

/** Page-level global host portals mounted once inside AppShell. */
export function AppHosts() {
  return (
    <>
      <FileViewerHost />
      <TabDragLayer />
      <TerminalHydrate />
      <BrowserHost />
    </>
  );
}
