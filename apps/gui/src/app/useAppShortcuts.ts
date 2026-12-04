import { useEffect, useRef } from "react";
import { dismissTopOverlay, hasActiveBackOverlay } from "../lib/backStack";
import { listCovered, requestConvSearch } from "../lib/convSearch";
import { hostIndexFromShortcut, switchHostWithRoute } from "../lib/useHosts";
import { windowCommand } from "../platform/capabilities";
import { toggleTerminal } from "../shell/terminal";
import type { TabId, ToolControl } from "../state/paneTypes";
import { navigate } from "../state/router";
import { toggleSidebar } from "../state/sidebarState";
import { startNew } from "./startNew";

/** Global keyboard shortcuts: host switch, terminal toggle, new chat, search, sidebar, tools, history. */
export function useAppShortcuts({
  hosts,
  activeHostId,
  listHidden,
  bottomTab,
  bottomShows,
  toolControl,
}: {
  hosts: readonly { id: string }[];
  activeHostId: string;
  listHidden: boolean;
  bottomTab: TabId | null;
  bottomShows: boolean;
  toolControl: ToolControl;
}) {
  const hostsRef = useRef({ hosts, activeHostId });
  hostsRef.current = { hosts, activeHostId };
  const listShownRef = useRef(true);
  listShownRef.current = !listHidden;
  const terminalKey = useRef(() => {});
  terminalKey.current = () => toggleTerminal(bottomTab, bottomShows);

  const toolsKey = useRef(toolControl.toggle);
  toolsKey.current = toolControl.toggle;

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented) return;
      if (hasActiveBackOverlay()) {
        if (e.altKey && !e.ctrlKey && e.key === "ArrowLeft") {
          e.preventDefault();
          dismissTopOverlay();
        }
        return;
      }
      const hostIdx = hostIndexFromShortcut(e);
      if (hostIdx !== null) {
        const { hosts: list } = hostsRef.current;
        if (list.length >= 2 && hostIdx < list.length) {
          e.preventDefault();
          void switchHostWithRoute(list[hostIdx].id);
          return;
        }
      }
      const mod = (e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey;
      if (mod && e.key === "`") {
        e.preventDefault();
        terminalKey.current();
      } else if (mod && e.key.toLowerCase() === "n") {
        e.preventDefault();
        startNew("chat");
      } else if (mod && e.key === ",") {
        e.preventDefault();
        window.location.hash = "/settings";
      } else if (mod && e.key.toLowerCase() === "k") {
        e.preventDefault();
        if (!listShownRef.current) toggleSidebar();
        if (!document.querySelector("[data-conv-search] input") || listCovered()) navigate();
        requestConvSearch();
      } else if (e.key === "F11") {
        e.preventDefault();
        windowCommand("fullscreen");
      } else if (mod && e.key.toLowerCase() === "b") {
        e.preventDefault();
        toggleSidebar();
      } else if (mod && e.key.toLowerCase() === "i") {
        e.preventDefault();
        toolsKey.current();
      } else if (e.altKey && !e.ctrlKey && (e.key === "ArrowLeft" || e.key === "ArrowRight")) {
        e.preventDefault();
        if (e.key === "ArrowLeft") history.back();
        else history.forward();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);
}
