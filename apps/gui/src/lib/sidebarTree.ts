// The conversation list's search and path helpers (features/conversation-list):
// query tokenization, 「内容里有」 rows from hub full-text hits, snippet match highlighting,
// and standalone chat directory paths. Tested in sidebarTree.test.ts.

import type { SessionSearchHit } from "@bindings/SessionSearchHit";

/** The words of a query, each matched on its own. */
export function searchTerms(query: string): string[] {
  return query.trim().toLowerCase().split(/\s+/).filter(Boolean);
}

/** One row of 「内容里有」: a conversation and the first passage that mentions the query. */
export type ContentRow = {
  agentId: string;
  title: string;
  snippet: string;
  archived: boolean;
  /** The message to open at, when the hit is a message. */
  messageId: string | null;
};

/**
 * The hub's hits as rows: one per conversation (its first hit, the hub ranks them), none for a
 * conversation the title matches already show (`shown`), and no topic hits (those are titles).
 */
export function contentRows(hits: readonly SessionSearchHit[], shown: ReadonlySet<string> = new Set()): ContentRow[] {
  const seen = new Set<string>();
  const rows: ContentRow[] = [];
  for (const hit of hits) {
    if (hit.role === "topic" || shown.has(hit.agent_id) || seen.has(hit.agent_id)) continue;
    seen.add(hit.agent_id);
    rows.push({
      agentId: hit.agent_id,
      title: hit.topic?.trim() || hit.agent_name,
      snippet: hit.snippet,
      archived: hit.archived,
      messageId: hit.message_id ?? null,
    });
  }
  return rows;
}

/** `text` cut into the stretches that match one of `terms` (ignoring case) and those that do not. */
export function markParts(text: string, terms: readonly string[]): { text: string; hit: boolean }[] {
  const needles = terms.map((t) => t.toLowerCase()).filter(Boolean);
  if (!needles.length || !text) return text ? [{ text, hit: false }] : [];
  const lower = text.toLowerCase();
  const parts: { text: string; hit: boolean }[] = [];
  let plain = 0;
  let i = 0;
  while (i < text.length) {
    // The longest term that starts here, so "oauth token" marks "oauth" whole.
    const len = Math.max(0, ...needles.filter((n) => lower.startsWith(n, i)).map((n) => n.length));
    if (!len) {
      i++;
      continue;
    }
    if (plain < i) parts.push({ text: text.slice(plain, i), hit: false });
    parts.push({ text: text.slice(i, i + len), hit: true });
    i += len;
    plain = i;
  }
  if (plain < text.length) parts.push({ text: text.slice(plain), hit: false });
  return parts;
}

/** Where a conversation outside any project lives: its own directory under the hub home. */
export function ownChatDir(hubHome: string, agentId: string): string {
  const sep = hubHome.includes("\\") && !hubHome.includes("/") ? "\\" : "/";
  return `${hubHome.replace(/[\\/]+$/, "")}${sep}chats${sep}${agentId}`;
}
