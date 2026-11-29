// Renaming a work group (docs/tasks/G1.md): the title the person types, as the hub will keep it.
// The hub trims the title and refuses a blank one; here a blank or unchanged title is simply
// not saved, so the editor goes back to the title it had. Pure, tested in workTitle.test.ts.

/** The title to save for `draft` over `current`, or undefined when nothing should be saved. */
export function workTitleChange(draft: string, current: string): string | undefined {
  const next = draft.trim();
  if (!next || next === current.trim()) return undefined;
  return next;
}

/** The toast the page shows once a rename went through. */
export const WORK_RENAMED_TOAST = "已更新工作组名称";
