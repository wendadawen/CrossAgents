// Team titles, agent names and list titles share trimming and no-op detection.
// A blank or unchanged draft closes the editor and leaves the stored title intact.

/** The title to save for `draft` over `current`, or undefined when nothing should be saved. */
export function workTitleChange(draft: string, current: string): string | undefined {
  const next = draft.trim();
  if (!next || next === current.trim()) return undefined;
  return next;
}

/** The toast the page shows once a rename went through. */
export const WORK_RENAMED_TOAST = "已更新团队名称";
