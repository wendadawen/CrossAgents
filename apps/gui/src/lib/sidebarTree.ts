// The conversation list's pure parts (shell/ConversationListPane.tsx, docs/design/v4 §5.3):
// which rows a search keeps, how rows fall into 置顶 and project groups, the 「内容里有」 rows
// from the hub's full-text hits, and where a row may be moved. Tested in sidebarTree.test.ts.

import type { SessionSearchHit } from "@bindings/SessionSearchHit";

/** The hub's own machine, as the machine filter and the node helpers name it. */
export const CENTRE_MACHINE = "centre";

/** What a row of the list needs for searching, grouping and moving. */
export type ListRow = {
  kind: "work" | "agent";
  id: string;
  title: string;
  /** The project's name; "" for a conversation outside any project. */
  project: string;
  /** The project's normalized path (`wsKey`): what rows are grouped by; "" outside any project. */
  projectKey: string;
  /** Extra words the search matches: model, vendor, machine. */
  searchText: string;
  machineKey: string;
  pin: string;
};

/** The words of a query, each matched on its own. */
export function searchTerms(query: string): string[] {
  return query.trim().toLowerCase().split(/\s+/).filter(Boolean);
}

/** Whether a row stays in the list for `query` on `machine` ("all" for every machine). */
export function rowMatches(row: ListRow, query: string, machine = "all"): boolean {
  if (machine !== "all" && row.machineKey !== machine) return false;
  const terms = searchTerms(query);
  if (!terms.length) return true;
  const text = [row.title, row.project, row.searchText].join(" ").toLowerCase();
  return terms.every((term) => text.includes(term));
}

export type RowGroups<T> = {
  pinned: T[];
  /** Project groups in order of their newest row (`rows` come newest first); "" is 不在项目里. */
  projects: { key: string; name: string; rows: T[] }[];
};

/** Pinned rows on their own, the rest by project. Pure; keeps the order rows come in. */
export function groupRows<T extends Pick<ListRow, "project" | "projectKey" | "pin">>(rows: readonly T[], pinned: ReadonlySet<string>): RowGroups<T> {
  const out: RowGroups<T> = { pinned: [], projects: [] };
  const byKey = new Map<string, RowGroups<T>["projects"][number]>();
  for (const row of rows) {
    if (pinned.has(row.pin)) {
      out.pinned.push(row);
      continue;
    }
    let group = byKey.get(row.projectKey);
    if (!group) {
      group = { key: row.projectKey, name: row.project, rows: [] };
      byKey.set(row.projectKey, group);
      out.projects.push(group);
    }
    group.rows.push(row);
  }
  return out;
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

/**
 * Whether dropping a dragged row on the group of `targetKey` ("" = 不在项目里) moves it: only a
 * conversation moves (a work group's lead stays with its rounds), and never into its own group.
 */
export function dropMoves(row: Pick<ListRow, "kind" | "projectKey">, targetKey: string): boolean {
  return row.kind === "agent" && row.projectKey !== targetKey;
}
