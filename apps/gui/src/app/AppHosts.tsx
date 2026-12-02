import { FileViewerHost } from "../features/files";
import { BrowserHost } from "../features/browser";
import { TabDragLayer } from "../tabs";
import { TerminalHydrate } from "../terminal";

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
