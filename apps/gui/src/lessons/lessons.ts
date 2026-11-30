// Troubleshooting records (docs/tasks/LESSONS.md): labels and the small functions the page,
// and the mock hub share. The types are the hub's (bindings/).

import type { Lesson } from "@bindings/Lesson";
import type { LessonOutcome } from "@bindings/LessonOutcome";
import type { LessonStatus } from "@bindings/LessonStatus";
import type { RunIssue } from "@bindings/RunIssue";

export type { Lesson, LessonOutcome, LessonStatus, RunIssue };

export const STATUS_LABEL: Record<LessonStatus, string> = {
  active: "在用",
  review: "待复核",
  superseded: "已被替换",
};

export const OUTCOME_LABEL: Record<LessonOutcome, string> = {
  resolved: "已解决",
  workaround: "临时绕过",
  unresolved: "未解决",
};

/** The colour of an outcome or status tag (expertise.css: exp-tag yellow / red). */
export function outcomeTone(o: LessonOutcome): string {
  return o === "resolved" ? "" : o === "workaround" ? "yellow" : "red";
}

export const shortId = (id: string) => id.slice(0, 8);

/**
 * A plain substring match over a record's words, for the mock hub (the hub itself searches
 * with FTS5); every term of `q` has to be found.
 */
export function lessonMatches(l: Lesson, q: string): boolean {
  const hay = [l.title, l.symptom, l.conditions, l.resolution, ...l.keywords].join("\n").toLowerCase();
  return q
    .toLowerCase()
    .split(/\s+/)
    .filter(Boolean)
    .every((term) => hay.includes(term));
}

/** The records as Markdown, the way `GET …/lessons/export` lays them out. */
export function exportLessons(list: Lesson[]): string {
  return list
    .map((l) =>
      [
        `## ${l.title}`,
        "",
        `- id: ${l.id}`,
        `- 状态: ${l.status} · 结果: ${l.outcome}`,
        l.keywords.length ? `- 关键词: ${l.keywords.join(", ")}` : "",
        l.conditions ? `- 条件: ${l.conditions}` : "",
        "",
        "### 症状",
        "",
        l.symptom,
        "",
        "### 处理",
        "",
        l.resolution,
        "",
      ]
        .filter((x, i, a) => x !== "" || a[i - 1] !== "")
        .join("\n"),
    )
    .join("\n");
}
