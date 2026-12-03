import { createContext, useContext } from "react";
import type { LiveTurn } from "./liveTurnModel";
import type { ToolDetailHook } from "./types";

type SideSlotValue = {
  hasSide: boolean;
  narrow: boolean;
  open: boolean;
  toggle: () => void;
  reply: () => void;
  dismissRequest: () => void;
  railLabel: string;
};

export const SideSlot = createContext<SideSlotValue>({
  hasSide: false,
  narrow: false,
  open: false,
  toggle: () => {},
  reply: () => {},
  dismissRequest: () => {},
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
export const CwdContext = createContext<string | undefined>(undefined);
export const ShownLive = createContext<{ id: string | null; set: (id: string | null) => void }>({
  id: null,
  set: () => {},
});

export function useLiveLineContexts() {
  return {
    cwd: useContext(CwdContext),
    info: useContext(LiveInfo),
    shown: useContext(ShownLive),
  };
}
