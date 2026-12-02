import { useEffect, useRef, useState } from "react";

/**
 * Danger in two clicks instead of a dialog: the first arms the control (it turns red and says
 * so), the second runs the action. Disarms by itself after a few seconds.
 */
export function useArmed(ms = 3000): { armed: boolean; click: (action: () => void) => void } {
  const [armed, setArmed] = useState(false);
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);
  return {
    armed,
    click(action) {
      clearTimeout(timer.current);
      if (armed) {
        setArmed(false);
        action();
      } else {
        setArmed(true);
        timer.current = setTimeout(() => setArmed(false), ms);
      }
    },
  };
}
