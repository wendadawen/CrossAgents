import { useEffect, useState } from "react";
import type { Agent } from "@bindings/Agent";
import { useBackHandler } from "../../lib/useBackHandler";
import { ProfileCard } from "../../ui/ProfileCard";
import { ProfileEditor } from "../../views/Agents";

/** 名片: a small dialog over the page (a bottom sheet on a phone); Esc or a click outside closes it. */
export function ProfileDialog({ agent, dir, onClose }: { agent: Agent; dir: string; onClose: () => void }) {
  const [editing, setEditing] = useState(false);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        onClose();
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [onClose]);
  useBackHandler(true, onClose);
  return (
    <div className="profile-scrim" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className={`profile-pop ${editing ? "editing" : "card-view"}`} role="dialog" aria-modal="true" aria-label="名片">
        {editing ? (
          <ProfileEditor agent={agent} onDone={onClose} />
        ) : (
          <ProfileCard agent={agent} dir={dir} onEdit={() => setEditing(true)} onClose={onClose} />
        )}
      </div>
    </div>
  );
}
