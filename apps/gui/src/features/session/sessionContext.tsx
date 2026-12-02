import { createContext, useContext, type RefObject } from "react";
import type { LiveTurn } from "../../liveTurn";
import type { ToolDetailHook } from "./types";

type SideSlotValue = {
  hasSide: boolean;
  narrow: boolean;
  open: boolean;
  toggle: () => void;
  canShowRail: boolean;
  railLabel: string;
};

export const SideSlot = createContext<SideSlotValue>({
  hasSide: false,
  narrow: false,
  open: false,
  toggle: () => {},
  canShowRail: false,
  railLabel: "团队",
});

export const useSideSlot = () => useContext(SideSlot);

const noopToolDetail: ToolDetailHook = (_agentId, step) => ({
  step,
  loading: false,
  retry: () => {},
});

export const ToolDetailContext = createContext<ToolDetailHook>(noopToolDetail);
export const useLazyToolDetail = () => useContext(ToolDetailContext);

export const LiveInfo = createContext<LiveTurn | undefined>(undefined);
export const Follow = createContext<{ el: RefObject<HTMLDivElement | null>; stick: RefObject<boolean> } | null>(null);
export const CwdContext = createContext<string | undefined>(undefined);
export const ShownLive = createContext<{ id: string | null; set: (id: string | null) => void }>({
  id: null,
  set: () => {},
});

export function useLiveLineContexts() {
  return {
    cwd: useContext(CwdContext),
    follow: useContext(Follow),
    info: useContext(LiveInfo),
    shown: useContext(ShownLive),
  };
}
