import { api } from "../api.ts";
import { sessionTitleChange, type SessionTitle } from "../lib/sessionTitle.ts";

/** All title writes use the existing Hub endpoints, which publish shared metadata updates. */
export async function saveSessionTitle(title: SessionTitle, draft: string): Promise<void> {
  const next = sessionTitleChange(title, draft);
  if (next === undefined) return;
  switch (title.kind) {
    case "soloTopic":
      await api.setTopic(title.agentId, next || null);
      break;
    case "workTitle":
      await api.renameWork(title.workId, next);
      break;
    case "memberName":
      await api.renameAgent(title.agentId, next);
      break;
  }
}
