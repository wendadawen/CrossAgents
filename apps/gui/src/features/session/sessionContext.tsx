import { createContext, useContext } from "react";
import type { AgentId } from "@bindings/AgentId";
import type { MessageId } from "@bindings/MessageId";
import type { LiveTurn } from "./liveTurnModel";
import type { ToolCall, ToolDetailHook } from "./types";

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

const noopToolDetail: ToolDetailHook = (_agentId, _messageId, step) => ({
  step,
  loading: false,
  retry: () => {},
});

export const ToolDetailContext = createContext<ToolDetailHook>(noopToolDetail);
export const ToolTurnContext = createContext<{ agentId: AgentId; messageId: MessageId } | undefined>(undefined);

export function useLazyToolDetail(step: ToolCall) {
  const useDetail = useContext(ToolDetailContext);
  const turn = useContext(ToolTurnContext);
  if (!turn) throw new Error("工具详情缺少 turn 身份");
  return useDetail(turn.agentId, turn.messageId, step);
}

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
