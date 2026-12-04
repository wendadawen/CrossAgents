import { useRef } from "react";
import { usePlatform } from "../../platform";

/** Conversation-local focus; panel visibility is owned by the app's tool layout. */
export function useSessionShell() {
  const paneRef = useRef<HTMLElement | null>(null);
  const narrow = usePlatform().layout === "narrow";
  const focusComposer = () => paneRef.current?.querySelector<HTMLTextAreaElement>(".dock .composer textarea")?.focus();

  return { paneRef, narrow, focusComposer };
}
