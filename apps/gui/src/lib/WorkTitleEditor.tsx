// An inline editor for a work group's title: Enter saves, Esc cancels, leaving the field saves.
import { useRef, useState } from "react";
import { useAutoFocus } from "../platform/input.ts";
import { isImeEvent } from "./ime.ts";
import { workTitleChange } from "./workTitle.ts";

export { WORK_RENAMED_TOAST } from "./workTitle.ts";

export function WorkTitleEditor({
  value,
  onSave,
  onCancel,
  className,
  label,
}: {
  value: string;
  /** Called with the trimmed new title; the editor does not close itself until this is called. */
  onSave: (title: string) => void;
  onCancel: () => void;
  className?: string;
  label: string;
}) {
  const [draft, setDraft] = useState(value);
  const canAutoFocus = useAutoFocus();
  // Enter (or Esc) unmounts the field, which may also blur it: the first ending wins.
  const done = useRef(false);
  const finish = (save: boolean) => {
    if (done.current) return;
    done.current = true;
    const next = save ? workTitleChange(draft, value) : undefined;
    if (next) onSave(next);
    else onCancel();
  };
  return (
    <input
      className={className}
      aria-label={label}
      value={draft}
      autoFocus={canAutoFocus}
      onChange={(e) => setDraft(e.target.value)}
      onKeyDown={(e) => {
        if (isImeEvent(e)) return;
        if (e.key === "Enter") {
          e.preventDefault();
          finish(true);
        } else if (e.key === "Escape") {
          e.preventDefault();
          finish(false);
        }
      }}
      onBlur={() => finish(true)}
      onClick={(e) => e.stopPropagation()}
    />
  );
}
