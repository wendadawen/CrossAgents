import { useEffect, useState } from "react";
import type { LandPolicy } from "@bindings/LandPolicy";
import type { PlanApproval } from "@bindings/PlanApproval";
import type { Run } from "@bindings/Run";
import { PRESETS, presetOf, presetPolicy, type Preset } from "../../lib/policy";
import { RailSection } from "./RailSection";
import styles from "./Session.module.css";

const MANUAL_AUTO = [
  { key: "manual", label: "手动" },
  { key: "auto", label: "自动" },
] as const;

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

/** Unified delegation preset (`我审批 / 半托管 / 全托管`) with collapsible fine-grained rules. */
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
  const plan: "manual" | "auto" = policy.plan_approval === "auto" ? "auto" : "manual";
  const land = policy.land;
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

  return (
    <RailSection
      id="run-policy"
      title="托管方式"
      aside={presetInfo ? presetInfo.label : "自定义"}
      action={!presetInfo ? <span className={styles.customPill}>自定义</span> : undefined}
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
        <p className={styles.policyHint}>
          {presetInfo ? presetInfo.hint : "已自定义计划或合并规则，可切换预设恢复统一模式"}
        </p>
      </div>
      <RailSection id="run-custom-rules" title="自定义规则" defaultOpen={false} compact>
        <div className="ca-work-set-row">
          <span title={plan === "auto" ? "Leader 拆好就开始" : "等你批准再开始"}>计划</span>
          <Seg
            label="计划"
            value={plan}
            options={[...MANUAL_AUTO]}
            disabled={busy}
            onChange={(v) => v !== plan && void save({ plan_approval: v === "auto" ? "auto" : "required" })}
          />
        </div>
        <div className="ca-work-set-row">
          <span
            title={
              land === "auto"
                ? `做完 Leader 自己合并到 ${run.base_branch}`
                : land === "pr"
                  ? "做完 Leader 开一个 PR"
                  : `做完等你合并到 ${run.base_branch}`
            }
          >
            合并
          </span>
          <Seg<string>
            label="合并"
            value={land}
            options={land === "pr" ? [...MANUAL_AUTO, { key: "pr", label: "PR" }] : [...MANUAL_AUTO]}
            disabled={busy}
            onChange={(v) => v !== land && void save({ land: v as LandPolicy })}
          />
        </div>
      </RailSection>
      {error && (
        <p className="ca-work-foot-err" role="alert" title={error}>
          {error}
        </p>
      )}
    </RailSection>
  );
}
