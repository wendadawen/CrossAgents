// What a session lost on the way back: the hub says so with an
// `agent.warning` — the conversation came back but its context did not, this is a new session,
// the code the run left was not restored. Folded into a turn like any warning, it would sit
// under an old message, or nowhere when no turn has started; so these are kept here too and
// shown at the top of the session until the person closes them.
//
// Collected from the moment the page loads, wherever it is: restoring from the run page and
// opening the session afterwards still shows them. Kept in localStorage across restarts.

import { useSyncExternalStore } from "react";
import type { HumanItem } from "@bindings/HumanItem";
import { onHubEvent } from "./hubEvents";
import { registerHostScoped, scopedStorageKey } from "./lib/hostScope";

/**
 * How the hub starts each of them; the words are the hub's own, matched here, never
 * rewritten: crates/hub/src/runtime.rs (`archive` / `start`), crates/orchestrator/src/landing.rs
 * (`lead_returned`).
 */
export const CONTINUITY_WARNINGS = ["对话记录恢复了，但", "这是新会话，没有带上之前的上下文", "对话保留了，但原执行代码没有恢复"];

export function isContinuityWarning(message: string): boolean {
  return CONTINUITY_WARNINGS.some((start) => message.startsWith(start));
}

export type Notice = { id: string; message: string; at: string };

const KEY = "crossagents.notices";
/** Per session, the newest few: an old one the person never closed does not pile up forever. */
const KEEP = 5;
const NONE: Notice[] = [];

let notices: Record<string, Notice[]> = load();
const listeners = new Set<() => void>();

function load(): Record<string, Notice[]> {
  try {
    const raw = typeof localStorage === "undefined" ? null : localStorage.getItem(scopedStorageKey(KEY));
    return raw ? (JSON.parse(raw) as Record<string, Notice[]>) : {};
  } catch {
    return {};
  }
}

function save() {
  try {
    localStorage.setItem(scopedStorageKey(KEY), JSON.stringify(notices));
  } catch {
    // Not kept across restarts, still shown now.
  }
  listeners.forEach((l) => l());
}

function subscribeNotices(listener: () => void) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

registerHostScoped({
  onSwitch: () => {
    notices = load();
    listeners.forEach((l) => l());
  },
  onRemoved: (hostId) => {
    try {
      localStorage.removeItem(scopedStorageKey(KEY, hostId));
    } catch {
      // Ignore storage cleanup errors.
    }
  },
});

onHubEvent((event) => {
  if (event.type !== "agent.warning" || !isContinuityWarning(event.data.message)) return;
  const agent = event.data.id;
  const mine = notices[agent] ?? NONE;
  // A reconnect replays events: the same one only once.
  if (mine.some((n) => n.id === event.id)) return;
  notices = { ...notices, [agent]: [...mine, { id: event.id, message: event.data.message, at: event.ts }].slice(-KEEP) };
  save();
});

/** The session's notices, oldest first. */
export function useNotices(agent: string): Notice[] {
  return useSyncExternalStore(subscribeNotices, () => notices[agent] ?? NONE);
}

export function dismissNotice(agent: string, id: string) {
  const left = (notices[agent] ?? NONE).filter((n) => n.id !== id);
  const next = { ...notices };
  if (left.length) next[agent] = left;
  else delete next[agent];
  notices = next;
  save();
}

// ---- Which items a run page shows -------------------------------------------------------------

/**
 * Whether a 「告诉你」 notice or a question belongs on `run`'s page. It belongs to the run it was
 * posted from and nowhere else: whoever reads `runs/<id>` is looking at that run, and everything
 * else waits on the home page, which lists them all.
 *
 * The hub tags each item with the run its author works in (`HumanItem.run_id`, from
 * `crates/orchestrator/src/human.rs`). When it did not — the author wrote from a conversation
 * rather than from a run — the tag is filled in here from the author: the run's lead speaks for
 * the run, so the lead's untagged items are the run's own. Matching on the run, not just on the
 * author, is what keeps another run's item, posted from a session this run shares, off the page.
 */
export function inRun(item: Pick<HumanItem, "run_id" | "from">, run: { id: string; planner: string }): boolean {
  return item.run_id ? item.run_id === run.id : item.from === run.planner;
}

/**
 * What the run waits on the person for, in the order the hub listed them: its open questions and
 * approvals. A notice (kind `notice`, e.g. run_finish's summary) only tells, so it is not here and
 * never makes the round 「等你」.
 */
export function waitingInRun(items: readonly HumanItem[], run: { id: string; planner: string }): HumanItem[] {
  return items.filter((item) => item.status === "open" && item.kind !== "notice" && inRun(item, run));
}
