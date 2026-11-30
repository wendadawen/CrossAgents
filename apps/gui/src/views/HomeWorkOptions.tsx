// What a new work group is set up with, behind the options button on the home page: how far it
// goes alone (托管), what its teammates may do, and who the teammates are. The Leader and the
// request are on the page itself; the form keeps everything here in the page's state so one
// submit reads it (Home.tsx). Explanations are tooltips; the form itself keeps short words.

import type { PluginInfo } from "@bindings/PluginInfo";
import { PRESETS, type Preset } from "../lib/policy";
import type { PermissionChoice } from "../lib/permission";
import type { Member } from "../lib/team";
import { PermissionPicks } from "../permissionPicks";
import { TeamDraftEditor } from "../team";
import styles from "./HomeWorkOptions.module.css";

export function HomeWorkOptions({
  plugins,
  preset,
  onPreset,
  permission,
  onPermission,
  team,
  fallback,
  onTeam,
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
}) {
  return (
    <div className={`card home-options ${styles.options}`} aria-label="工作组选项">
      <div className={styles.section}>
        <span className={styles.label} title={PRESETS.find((p) => p.key === preset)?.hint}>
          托管
        </span>
        <div className="segmented" role="radiogroup" aria-label="托管">
          {PRESETS.map((p) => (
            <button key={p.key} type="button" role="radio" aria-checked={preset === p.key} className={preset === p.key ? "active" : ""} title={p.hint} onClick={() => onPreset(p.key)}>
              {p.label}
            </button>
          ))}
        </div>
      </div>
      <div className={styles.section}>
        <span className={styles.label} title="队员做事时，危险操作怎么处理">
          队员权限
        </span>
        <PermissionPicks variant="compact" label="队员权限" value={permission} onChange={onPermission} plugin={team[0]?.plugin} />
      </div>
      <div className={styles.section}>
        <span className={styles.label} title="每人一次做一个任务，几人就最多同时做几个">
          团队
        </span>
        <TeamDraftEditor plugins={plugins} team={team} fallback={fallback} onChange={onTeam} />
      </div>
    </div>
  );
}
