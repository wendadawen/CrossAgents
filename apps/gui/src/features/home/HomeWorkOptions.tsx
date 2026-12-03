import type { PluginInfo } from "@bindings/PluginInfo";
import type { PermissionChoice } from "../../lib/permission";
import type { Member } from "../../lib/team";
import { PermissionPicks } from "../../ui/PermissionPicks";
import { TeamDraftEditor } from "../../ui/TeamEditor";
import styles from "./HomeWorkOptions.module.css";
import homeStyles from "./Home.module.css";

/** Work-group permission and team draft options tucked behind the Home composer's options toggle. */
export function HomeWorkOptions({
  plugins,
  permission,
  onPermission,
  team,
  fallback,
  onTeam,
}: {
  plugins: PluginInfo[] | undefined;
  permission: PermissionChoice;
  onPermission: (p: PermissionChoice) => void;
  team: Member[];
  /** What "+ 添加队员" adds when the team is empty. */
  fallback?: Member;
  onTeam: (team: Member[]) => void;
}) {
  const cursorTeam = team.some((member) => plugins?.some(
    (plugin) => plugin.name === member.plugin && plugin.driver === "cursor-native",
  ));
  return (
    <div className={`card ${homeStyles.homeOptions} ${styles.options}`} aria-label="团队选项">
      <div className={styles.section}>
        <span className={styles.label} title="队员做事时，危险操作怎么处理">
          队员权限
        </span>
        <PermissionPicks variant="compact" label="队员权限" value={permission} onChange={onPermission} plugin={team[0]?.plugin} cursorNative={cursorTeam} />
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
