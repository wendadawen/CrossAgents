import { useEffect, useState } from "react";
import type { LandPolicy } from "@bindings/LandPolicy";
import type { PlanApproval } from "@bindings/PlanApproval";
import type { Run } from "@bindings/Run";
import { PRESETS, presetOf, presetPolicy, type Preset } from "../../lib/policy";
import { InfoTip } from "../../ui";
import { RailSection } from "./RailSection";
import styles from "./Session.module.css";
import workStyles from "./WorkSide.module.css";

export function Seg<T extends string>({
  value,
  options,
  onChange,
  disabled,
  label,
  className = "",
}: {
  value?: T;
  options: { key: T; label: string; title?: string }[];
  onChange: (v: T) => void;
  disabled?: boolean;
  label: string;
  className?: string;
}) {
  return (
    <div className={`v3-seg ${className}`.trim()} role="radiogroup" aria-label={label}>
      {options.map((o) => (
        <button
          key={o.key}
          type="button"
          role="radio"
          aria-checked={value === o.key}
          className={value === o.key ? "on" : ""}
          title={o.title}
          disabled={disabled}
          onClick={() => onChange(o.key)}
        >
          {o.label}
        </button>
      ))}
    </div>
  );
}

/** Unified delegation preset (`我审批 / 半托管 / 全托管`). */
export function RoundSettings({
  run,
  onSavePolicy,
}: {
  run: Run;
  onSavePolicy: (body: { plan_approval?: PlanApproval; land?: LandPolicy }) => Promise<Run["config"]["policy"]>;
}) {
  const [policy, setPolicy] = useState(run.config.policy);
  useEffect(() => setPolicy(run.config.policy), [run.id, run.config.policy]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const currentPreset = presetOf(policy);
  const presetInfo = PRESETS.find((p) => p.key === currentPreset);

  async function save(body: { plan_approval?: PlanApproval; land?: LandPolicy }) {
    setBusy(true);
    setError(undefined);
    try {
      const next = await onSavePolicy(body);
      setPolicy(next);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
    }
  }

  const pickPreset = (preset: Preset) => {
    if (preset === currentPreset) return;
    const next = presetPolicy(preset, policy);
    void save({ plan_approval: next.plan_approval, land: next.land });
  };

  const presetTip = PRESETS.map((p) => `${p.label}：${p.hint}`).join("\n");

  return (
    <RailSection
      id="run-policy"
      title="托管方式"
      aside={presetInfo ? <span title={presetInfo.hint}>{presetInfo.label}</span> : undefined}
      action={<InfoTip text={presetTip} />}
      defaultOpen
    >
      <div className={styles.presetWrap}>
        <Seg<Preset>
          label="托管方式"
          value={currentPreset}
          options={PRESETS.map((p) => ({ key: p.key, label: p.label, title: p.hint }))}
          disabled={busy}
          className={styles.presetSeg}
          onChange={pickPreset}
        />
      </div>
      {error && (
        <p className={workStyles.workFootErr} role="alert" title={error}>
          {error}
        </p>
      )}
    </RailSection>
  );
}
