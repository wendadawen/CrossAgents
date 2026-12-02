// System notices: a turn that ends while the window is not in front gets a desktop toast.
// The rule is one line — say it, and let the desktop backend drop it when the window has focus
// (src-tauri/src/desktop.rs). So switching to another app and back does not lose the fact that
// something finished, and sitting in the window does not produce toasts.

import { useEffect, useRef } from "react";
import { sessionHref } from "../lib/text";
import { notifyPlatform, onPlatformNoticeOpen } from "../platform/desktop";
import { useAgents } from "./agents";
import { onHubEvent } from "../hubEvents";
import { noticeName, noticeText, noticeWho } from "../lib/notify";
import { useRunTree } from "./runTree";

/**
 * Says when a turn ends, and opens the conversation the person clicks. Mounted once, by `App`.
 */
export function useSystemNotices() {
  const agents = useAgents();
  const runs = useRunTree();
  // Read at event time, so a name (or a round) that arrives later is still the one used.
  const names = useRef(agents.data);
  names.current = agents.data;
  const rounds = useRef(runs.data);
  rounds.current = runs.data;

  useEffect(
    () =>
      onHubEvent((event) => {
        if (event.type !== "agent.turn_completed") return;
        const { id, stop_reason } = event.data;
        // Leader, teammate or a one-person chat: the person cares most which one finished.
        const agent = names.current?.find((a) => a.id === id);
        const who = noticeWho(id, agent, rounds.current ?? []);
        const notice = noticeText(noticeName(agent, id, who), who, stop_reason);
        if (notice) notifyPlatform({ ...notice, agentId: id });
      }),
    [],
  );

  // Clicking the toast brings the window back (main.cts) and opens that conversation here.
  useEffect(
    () =>
      onPlatformNoticeOpen((agentId) => {
        window.location.hash = sessionHref(agentId);
      }),
    [],
  );
}
