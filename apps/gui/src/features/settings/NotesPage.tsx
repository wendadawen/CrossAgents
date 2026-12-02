// 设置 → 团队笔记: the notes agents share across runs (`note_write scope=team`), read-only.
// The hub keeps one set for all projects, so there is nothing to group or filter by.
import { useMemo, useState } from "react";
import { api } from "../../api";
import { agentName } from "../../lib/text";
import { useAgents } from "../../components";
import { useSharedHubResource } from "../../hubCacheStore";
import { Banner } from "../../ui/Banner";
import { toNoteRows } from "./model";
import { NoteList } from "./NoteList";

export function NotesPage() {
  const agents = useAgents().data;
  const notes = useSharedHubResource(
    "notes:team",
    () => api.notes("team").then((r) => r.notes),
    (e) => e.type === "note.written" && e.data.scope === "team",
  );
  const [open, setOpen] = useState<ReadonlySet<string>>(() => new Set());
  const rows = useMemo(() => toNoteRows(notes.data ?? [], (id) => agentName(agents, id)), [notes.data, agents]);

  const toggle = (key: string) =>
    setOpen((prev) => {
      const next = new Set(prev);
      if (!next.delete(key)) next.add(key);
      return next;
    });

  if (notes.error && !notes.data) return <Banner tone="error">{notes.error}</Banner>;
  if (!notes.data) return null;
  return <NoteList rows={rows} open={open} onToggle={toggle} />;
}
