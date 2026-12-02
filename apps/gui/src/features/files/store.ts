import { useEffect, useRef, useState } from "react";
import { browserAvailable, isHtmlPath, openBrowserFile } from "../browser";
import { closeFile, openFile, registerFileOpener, useCurrentFile, type CurrentOpenFile } from "../../lib/fileViewer";
import type { FileScope } from "./model";

export type { CurrentOpenFile };
export { closeFile, openFile, useCurrentFile };

/** Open `.html` files in a browser tab when available, otherwise run `fallback`. */
export function openHtmlOrFallback(scope: FileScope, path: string, fallback: () => void) {
  if (isHtmlPath(path) && browserAvailable()) {
    void openBrowserFile(scope, path).catch(fallback);
    return;
  }
  fallback();
}

registerFileOpener((target, show) => {
  openHtmlOrFallback(target.scope, target.path, show);
});

/** Show the copy notice briefly without interrupting the viewer. */
export function useCopyNotice() {
  const [visible, setVisible] = useState(false);
  const timer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);
  const show = (copy: boolean) => {
    clearTimeout(timer.current);
    setVisible(copy);
    if (copy) timer.current = setTimeout(() => setVisible(false), 5000);
  };
  return { visible, show };
}
