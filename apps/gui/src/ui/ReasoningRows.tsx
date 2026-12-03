// The reasoning rows under a model list: Effort and Speed, as pills. The footer of the model
// chip's menu on the start page and in a conversation shows them, so one chip holds
// Model / Effort / Speed (see lib/reasoning.ts for what a model offers).

import type { ReactNode } from "react";
import { cursorModeLabel, hasReasoning, type ReasoningChoices } from "../lib/reasoning";
import { t } from "../lib/i18n";
import styles from "./ReasoningRows.module.css";

type Pill = { key: string; label: string; title?: string; on: boolean; onPick: () => void };

function PillRow({ label, pills }: { label: string; pills: Pill[] }) {
  return (
    <div className={styles.row}>
      <span className={styles.footerLabel}>{label}</span>
      <div className={styles.effortPills}>
        {pills.map((p) => (
          <button key={p.key} type="button" className={`${styles.effortPill} ${p.on ? styles.effortPillOn : ""}`.trim()} title={p.title} onClick={p.onPick}>
            {p.label}
          </button>
        ))}
      </div>
    </div>
  );
}

/** The pick the rows show and what choosing a pill does ("" is the model's default / Standard). */
export type ReasoningPick = {
  model: string | null | undefined;
  effort: string;
  speed: string;
  onEffort: (effort: string) => void;
  onSpeed: (speed: string) => void;
  /** Cursor / Antigravity: another offered ID of the same base. */
  onVariant: (model: string) => void;
};

/** The footer of a model menu, or nothing when the model offers no reasoning choice. */
export function reasoningFooter(choices: ReasoningChoices, pick: ReasoningPick): ReactNode | undefined {
  if (!hasReasoning(choices)) return undefined;
  return (
    <>
      {choices.variants.length > 0 ? (
        <PillRow
          label={t("home.effort")}
          pills={choices.variants.map((v) => ({ key: v, label: cursorModeLabel(v), title: v, on: v === pick.model, onPick: () => pick.onVariant(v) }))}
        />
      ) : choices.levels.length > 0 ? (
        <PillRow
          label={t("home.effort")}
          pills={[
            { key: "", label: t("home.effortDefault"), on: !pick.effort, onPick: () => pick.onEffort("") },
            ...choices.levels.map((l) => ({ key: l.value, label: l.label, on: pick.effort === l.value, onPick: () => pick.onEffort(l.value) })),
          ]}
        />
      ) : null}
      {choices.speeds.length > 0 && (
        <PillRow
          label={t("home.speed")}
          pills={[
            { key: "", label: t("home.speedStandard"), on: !pick.speed, onPick: () => pick.onSpeed("") },
            ...choices.speeds.map((s) => ({ key: s.id, label: s.name, title: s.id, on: pick.speed === s.id, onPick: () => pick.onSpeed(s.id) })),
          ]}
        />
      )}
    </>
  );
}
