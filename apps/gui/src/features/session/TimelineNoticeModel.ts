import type { TimelineEntry } from "@bindings/TimelineEntry";
import { sameErrorReason } from "../../lib/errors.ts";
import type { Note } from "./types";

export type NoticeEntry = Extract<TimelineEntry, { kind: "notice" }>;
type StreamEntry = TimelineEntry | Note;
type NoticeGroup = { item: StreamEntry; attempts?: NoticeEntry[] };

function errorNotice(item: StreamEntry): NoticeEntry | undefined {
  return "kind" in item && item.kind === "notice" && item.level === "error" ? item : undefined;
}

/** Group adjacent failures only, keeping their original event identities, order and diagnostics. */
export function groupTimelineNotices(items: readonly StreamEntry[]): NoticeGroup[] {
  const groups: NoticeGroup[] = [];
  for (const item of items) {
    const error = errorNotice(item);
    const previous = groups.at(-1);
    const previousError = previous && errorNotice(previous.item);
    if (error && previous && previousError && sameErrorReason(previousError, error)) {
      (previous.attempts ??= [previousError]).push(error);
    } else {
      groups.push({ item });
    }
  }
  return groups;
}
