import { useCallback, useEffect, useState, type FormEvent } from "react";
import type { PairStep } from "../bridge";
import { codeFailure, codeStepIndex, previewCode, type CodeFailure } from "./link";

export type PairingCodeState = ReturnType<typeof usePairingCode>;

export function usePairingCode(opts: {
  active?: boolean;
  onPairCode: (code: string) => Promise<void>;
  onSubscribePairStep: (listener: (step: PairStep) => void) => () => void;
  onSuccess?: () => void;
  formatError?: (raw: string) => string;
}) {
  const { active = true, onPairCode, onSubscribePairStep, onSuccess, formatError } = opts;
  const [code, setCode] = useState("");
  const [busy, setBusy] = useState(false);
  const [step, setStep] = useState<PairStep>();
  const [failure, setFailure] = useState<{ error: string; next: CodeFailure }>();
  const [now, setNow] = useState(() => new Date());

  useEffect(() => {
    if (!active || !code.trim()) return;
    const timer = window.setInterval(() => setNow(new Date()), 1000);
    return () => window.clearInterval(timer);
  }, [active, code]);

  const preview = previewCode(code, now);
  const stepIndex = codeStepIndex(step);

  const updateCode = useCallback((next: string) => {
    setCode(next);
    setFailure(undefined);
  }, []);

  const reset = useCallback(() => {
    setCode("");
    setFailure(undefined);
    setStep(undefined);
  }, []);

  const onSubmit = async (e: FormEvent) => {
    e.preventDefault();
    if (!preview?.ok || busy) return;
    setBusy(true);
    setFailure(undefined);
    setStep(undefined);
    const off = onSubscribePairStep(setStep);
    try {
      await onPairCode(code.trim());
      setCode("");
      setStep(undefined);
      setFailure(undefined);
      onSuccess?.();
    } catch (err) {
      const raw = err instanceof Error ? err.message : String(err);
      const error = formatError ? formatError(raw) : raw;
      setFailure({ error, next: codeFailure(error) });
    } finally {
      off();
      setStep(undefined);
      setBusy(false);
    }
  };

  return {
    code,
    setCode: updateCode,
    busy,
    step,
    stepIndex,
    failure,
    now,
    preview,
    reset,
    onSubmit,
  };
}
