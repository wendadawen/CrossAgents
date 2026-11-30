// Who a queued message came from, as the "接下来" panel labels it. A person's own message gets no
// label; the orchestrator's messages (a round's kickoff) read 系统; another agent's message reads
// with that agent's name. A system notice is never queued (lib/conversation.ts `inQueue`): it has
// a line of its own over the input (views/NoticeStrip.tsx), so it gets no label here.
// Pure, tested in queueSource.test.ts.
import type { MessageSource } from "@bindings/MessageSource";

/** The label for a queued message's sender, or undefined when it needs none (the person's own). */
export function queueSourceLabel(
  from: MessageSource | null | undefined,
  agents: readonly { id: string; name: string }[],
): string | undefined {
  if (!from || from.kind === "human" || from.kind === "answer" || from.kind === "notice") return undefined;
  if (from.kind === "agent") return agents.find((a) => a.id === from.agent_id)?.name ?? "队友";
  return "系统";
}
