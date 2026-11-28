import { useEffect, useRef } from "react";
import { registerBackHandler } from "./backStack.ts";

/** Binds an overlay/sheet/drawer close callback to the LIFO hardware-back stack while `active`. */
export function useBackHandler(active: boolean, onBack: () => void) {
  const ref = useRef(onBack);
  ref.current = onBack;
  useEffect(() => {
    if (!active) return;
    return registerBackHandler(() => {
      ref.current();
    });
  }, [active]);
}
