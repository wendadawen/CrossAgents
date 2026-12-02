import { useEffect, useState } from "react";
import type { Run } from "@bindings/Run";
import { api, errorText, type ApplyReport, type IntegrationStatus } from "../../api";

export function useApplyRun(run: Run, eligible: boolean) {
  const [status, setStatus] = useState<IntegrationStatus>();
  const [report, setReport] = useState<ApplyReport>();
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (!eligible) return;
    let live = true;
    api.getIntegration(run.id).then((s) => { if (live) setStatus(s); }).catch((e) => {
      if (live && (e as { status?: number }).status !== 403) setError(errorText(e));
    });
    return () => { live = false; };
  }, [eligible, run.id, run.updated_at]);

  async function apply() {
    setBusy(true);
    setError("");
    try {
      const result = await api.applyRun(run.id);
      setReport(result);
      setStatus(await api.getIntegration(run.id));
    } catch (e) {
      if ((e as { status?: number }).status !== 403) setError(errorText(e));
    } finally {
      setBusy(false);
    }
  }

  return { status, report, error, busy, apply };
}
