// What the 设置 → 团队笔记 page shows: the hub's team notes as rows, newest first. Pure.
import { full, when } from "../../lib/time.ts";

/** The fields of a hub `Note` this page reads. */
export type NoteInput = { scope: string; key: string; text: string; author: string; updated_at: string };

export type NoteRow = {
  key: string;
  /** The writer's name. */
  author: string;
  /** "12 分钟前", "昨天 18:40". */
  when: string;
  /** The exact time, for the hover hint. */
  whenFull: string;
  /** The first line that says something, without its Markdown marks. */
  preview: string;
  /** The whole note, Markdown. */
  text: string;
};

const PREVIEW_CHARS = 120;

/** "# 标题" → "标题", "- 一条" → "一条"; empty and fence lines are skipped. */
export function previewOf(text: string): string {
  for (const raw of text.split("\n")) {
    const line = raw
      .trim()
      .replace(/^(#{1,6}|[-*+]|\d+[.)]|>)\s+/, "")
      .replace(/[*_`]/g, "")
      .trim();
    if (!line || /^(```|~~~|---+|\*\*\*+)/.test(raw.trim())) continue;
    return line.length > PREVIEW_CHARS ? `${line.slice(0, PREVIEW_CHARS)}…` : line;
  }
  return "";
}

/** Team notes only, newest first; `nameOf` turns an agent id into the name to show. */
export function toNoteRows(notes: NoteInput[], nameOf: (id: string) => string, now: Date = new Date()): NoteRow[] {
  return notes
    .filter((n) => n.scope === "team")
    .sort((a, b) => Date.parse(b.updated_at) - Date.parse(a.updated_at) || a.key.localeCompare(b.key))
    .map((n) => ({
      key: n.key,
      author: nameOf(n.author),
      when: when(n.updated_at, now),
      whenFull: full(n.updated_at),
      preview: previewOf(n.text),
      text: n.text,
    }));
}
