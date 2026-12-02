import { useEffect, useRef, useState } from "react";
import type { UpdateState } from "../bridge";
import { getUpdatesBridge } from "../platform/bridge.ts";
import { afterReport, countingDown, shouldReport, type Reported } from "./autoUpdate";
import { hasUnkept } from "./draft";

/**
 * Where the GUI's own update stands, kept current (src-tauri/src/updates.rs). `null` where nothing
 * updates (a development build, the page in a browser); `undefined` until the first answer.
 */
export function useUpdateState(): [UpdateState | null | undefined, (state: UpdateState | null) => void] {
  const bridge = getUpdatesBridge();
  const [state, setState] = useState<UpdateState | null>();
  useEffect(() => {
    if (!bridge) return setState(null);
    void bridge.get().then(setState, () => setState(null));
    return bridge.onState(setState);
  }, [bridge]);
  return [state, setState];
}

/**
 * Tells the desktop when the person types, clicks or scrolls, and whether a draft would be
 * lost, so a downloaded update installs only once they are away (lib/autoUpdate.ts).
 */
export function useActivityReport(state: UpdateState | null | undefined) {
  const bridge = getUpdatesBridge();
  const counting = useRef(false);
  counting.current = countingDown(state);
  useEffect(() => {
    const send = bridge?.activity;
    if (!send) return;
    let last: Reported = {};
    const report = (input: boolean) => {
      const now = Date.now();
      const hold = hasUnkept();
      if (!shouldReport(last, now, input, hold, counting.current)) return;
      last = afterReport(last, now, input, hold);
      send.call(bridge, input, hold);
    };
    const onInput = () => report(true);
    const events = ["keydown", "pointerdown", "wheel", "touchstart"] as const;
    for (const name of events) window.addEventListener(name, onInput, { capture: true, passive: true });
    // Drafts are written a moment after typing, so the hold is looked at again on its own.
    const timer = setInterval(() => report(false), 5_000);
    return () => {
      for (const name of events) window.removeEventListener(name, onInput, { capture: true });
      clearInterval(timer);
    };
  }, [bridge]);
}
