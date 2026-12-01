import type { Agent } from "@bindings/Agent";

/** The first non-empty line of `text`, trimmed. */
export function firstLine(text?: string | null): string {
  for (const line of (text ?? "").split(/\r?\n/)) {
    const s = line.trim();
    if (s) return s;
  }
  return "";
}

/** That first line cut at its first sentence, so a gist fits one line. */
export function firstSentence(text?: string | null): string {
  const line = firstLine(text);
  const match = line.match(/^.*?[。！？]|^.*?\.(?=\s|$)/);
  return (match ? match[0] : line).trim();
}

/** `text` when it says more than its first line (so there is something to open), else nothing. */
export function beyondFirstLine(text?: string | null): string | undefined {
  const full = (text ?? "").trim();
  return full && full !== firstLine(full) ? full : undefined;
}

/** Avatar colours, matching `AgentProfile::COLORS` in the hub. */
export const AVATAR_COLORS = ["indigo", "violet", "rose", "amber", "emerald", "teal", "sky", "slate"] as const;

/** A stable colour from the palette for any text (a workspace path, an agent name). */
export function hueOf(text: string): (typeof AVATAR_COLORS)[number] {
  let h = 0;
  for (const c of text) h = (h * 31 + c.charCodeAt(0)) >>> 0;
  // Slate is for "no colour"; generated colours skip it.
  return AVATAR_COLORS[h % (AVATAR_COLORS.length - 1)];
}

/** A stable colour for agents that did not pick one. */
export function colorOf(agent: Agent): string {
  const picked = agent.profile?.color;
  if (picked && (AVATAR_COLORS as readonly string[]).includes(picked)) return picked;
  return hueOf(agent.name);
}

/** What people and teammates call the agent ("Luna"); renamable, separate from its id and model. */
export const displayName = (agent: Agent): string => agent.name;

/** The name to show for `id`: the agent's, or its short id. */
export function agentName(agents: Agent[] | undefined, id: string | null): string {
  if (!id) return "—";
  return agents?.find((a) => a.id === id)?.name ?? id.slice(0, 8);
}

/** Whether `key` (from a link or a pane) names this agent: its id, or its name ignoring case. */
export const isAgent = (agent: Agent, key: string | null | undefined): boolean =>
  !!key && (agent.id === key || agent.name.toLowerCase() === key.toLowerCase());

/** A conversation's link, by id so a rename does not break it (a name still opens it). */
export const sessionHref = (agent: Agent | string): string =>
  `#/s/${encodeURIComponent(typeof agent === "string" ? agent : agent.id)}`;
