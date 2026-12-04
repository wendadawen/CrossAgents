import { useState } from "react";
import type { RunDetail } from "@bindings/RunDetail";
import { ApiError, api, errorText } from "../../api";
import { useAgents } from "../../state/agents";
import { navigate } from "../../state/router";
import { ACTIVE_RUN } from "../../state/runTree";

export function useDeleteRun(detail: RunDetail, onClose: () => void) {
  const { run } = detail;
  const agents = useAgents();
  const live = ACTIVE_RUN.includes(run.status);
  const landed = run.delivery?.state === "merged" || run.delivery?.state === "squashed";
  const [branches, setBranches] = useState(landed);
  const [cancelled, setCancelled] = useState(false);
  const [files, setFiles] = useState<string[]>([]);
  const [error, setError] = useState<string>();
  const [busy, setBusy] = useState(false);

  async function remove(force: boolean) {
    setBusy(true);
    setError(undefined);
    try {
      if (live && !cancelled) {
        await api.cancelRun(run.id);
        setCancelled(true);
      }
      await api.deleteRun(run.id, { branches, force });
      const here = window.location.hash.startsWith(`#/work/${run.work_id}`);
      onClose();
      if (here) navigate("");
    } catch (err) {
      setFiles(err instanceof ApiError ? err.files : []);
      setError(errorText(err));
      setBusy(false);
    }
  }

  return { agents: agents.data, live, landed, branches, setBranches, files, error, busy, remove };
}
