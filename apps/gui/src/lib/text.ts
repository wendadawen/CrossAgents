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

/** Avatar colour palette. */
export const AVATAR_COLORS = ["indigo", "violet", "rose", "amber", "emerald", "teal", "sky", "slate"] as const;
export type AvatarColor = (typeof AVATAR_COLORS)[number];

/** A stable colour from the palette for any text (a workspace path, an agent name). */
export function hueOf(text: string): AvatarColor {
  let h = 0;
  for (const c of text) h = (h * 31 + c.charCodeAt(0)) >>> 0;
  // Slate is for "no colour"; generated colours skip it.
  return AVATAR_COLORS[h % (AVATAR_COLORS.length - 1)];
}

/** Deterministic avatar colour keyed strictly on `agent.id`. */
export function colorOf(agent: Agent): AvatarColor {
  return hueOf(agent.id);
}

/** What people and teammates call the agent ("Luna"); renamable, separate from its id and model. */
export const displayName = (agent: Agent): string => agent.name;

/** The name to show for `id`: the agent's, or its short id. */
export function agentName(agents: Agent[] | undefined, id: string | null): string {
  if (!id) return "—";
  return agents?.find((a) => a.id === id)?.name ?? id.slice(0, 8);
}

/** A conversation's link, keyed strictly by agent id. */
export const sessionHref = (agent: Agent | string, roundId?: string | null): string =>
  `#/s/${encodeURIComponent(typeof agent === "string" ? agent : agent.id)}${roundId ? `/round/${encodeURIComponent(roundId)}` : ""}`;
