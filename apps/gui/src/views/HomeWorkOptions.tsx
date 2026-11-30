// What a new work group is set up with, behind the options button on the home page: how far it
// goes alone (托管), what its teammates may do, who the teammates are, and the caps. The Leader
// and the request are on the page itself; the form keeps everything here in the page's state
// so one submit reads it (Home.tsx).

import type { PluginInfo } from "@bindings/PluginInfo";
import { PRESETS, type Preset } from "../lib/policy";
import type { PermissionChoice } from "../lib/permission";
import type { Member } from "../lib/team";
import { PermissionPicks } from "../permissionPicks";
import { TeamDraftEditor } from "../team";
import styles from "./HomeWorkOptions.module.css";

export type Caps = { usd: string; minutes: string; kTokens: string };

export function HomeWorkOptions({
  plugins,
  preset,
  onPreset,
  permission,
  onPermission,
  team,
  fallback,
  onTeam,
  caps,
  onCaps,
}: {
  plugins: PluginInfo[] | undefined;
  preset: Preset;
  onPreset: (p: Preset) => void;
  permission: PermissionChoice;
  onPermission: (p: PermissionChoice) => void;
  team: Member[];
  /** What "+ 添加队员" adds when the team is empty. */
  fallback: Member;
  onTeam: (team: Member[]) => void;
  caps: Caps;
  onCaps: (caps: Caps) => void;
}) {
  const cap = (key: keyof Caps, label: string) => (
    <label className={styles.cap}>
      <span className={styles.hint}>{label}</span>
      <input type="number" min={0} step="any" value={caps[key]} placeholder="不限" onChange={(e) => onCaps({ ...caps, [key]: e.target.value })} />
    </label>
  );
  return (
    <div className={`card home-options ${styles.options}`} aria-label="工作组选项">
      <div className={styles.section}>
        <span className={styles.label}>托管</span>
        <div className="segmented" role="radiogroup" aria-label="托管">
          {PRESETS.map((p) => (
            <button key={p.key} type="button" role="radio" aria-checked={preset === p.key} className={preset === p.key ? "active" : ""} title={p.hint} onClick={() => onPreset(p.key)}>
              {p.label}
            </button>
          ))}
        </div>
        <span className={styles.hint}>{PRESETS.find((p) => p.key === preset)?.hint}</span>
      </div>
      <div className={styles.section}>
        <span className={styles.label}>队员权限</span>
        <PermissionPicks label="队员权限" value={permission} onChange={onPermission} plugin={team[0]?.plugin} />
      </div>
      <div className={styles.section}>
        <span className={styles.label}>团队</span>
        <TeamDraftEditor plugins={plugins} team={team} fallback={fallback} onChange={onTeam} />
      </div>
      <div className={styles.section}>
        <span className={styles.label}>预算上限（可选）</span>
        <div className={styles.caps}>
          {cap("usd", "金额（$）")}
          {cap("minutes", "时间（分钟）")}
          {cap("kTokens", "千 tokens")}
        </div>
      </div>
    </div>
  );
}
