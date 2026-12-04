import { t } from "../../lib/i18n";
import { usePlatform } from "../../platform";
import { replaceNavigate } from "../../state/router";
import { ErrorBox } from "../../ui";
import styles from "./Home.module.css";
import { HomeComposer } from "./HomeComposer";
import { HomeHero } from "./HomeHero";
import { HomeWorkOptions } from "./HomeWorkOptions";
import { useHomeController } from "./useHomeController";

/** Start with one composer. Workspace and team settings appear on demand. */
export function HomePage() {
  const { layout, input } = usePlatform();
  const narrow = layout === "narrow";
  const touch = input === "touch";

  const ctrl = useHomeController({
    narrow,
    noModelsText: t("home.noModels"),
    onChatCreated: (agentId) => replaceNavigate("s", agentId),
    onRunCreated: (workId, runId) => replaceNavigate("work", workId, runId),
  });

  const cursorLead = ctrl.mode === "run" && ctrl.pluginsData?.some(
    (plugin) => plugin.name === ctrl.lead?.plugin && plugin.driver === "cursor-native",
  );

  return (
    <div className={`page ca-home-page ${styles.page}`}>
      <div className={`page-inner home ca-home ${styles.home}`}>
        <HomeHero greeting={t("home.greeting")} />
        <HomeComposer ctrl={ctrl} narrow={narrow} touch={touch} />
        <div className={styles.homeNote}>
          {ctrl.missing && <span>{ctrl.missing}</span>}
          {ctrl.missing && cursorLead && " · "}
          {cursorLead && (
            <span title="新团队的 Leader 采用默认权限，Cursor 可能无法调用协作 MCP 工具。队员权限仅作用于队员。">
              Cursor Leader 默认权限下 MCP 受限
            </span>
          )}
        </div>
        {ctrl.options && ctrl.mode === "run" && (
          <HomeWorkOptions
            plugins={ctrl.pluginsData}
            permission={ctrl.workPermission}
            capabilities={ctrl.workPermissionCapabilities}
            onPermission={ctrl.setWorkPermission}
            team={ctrl.team}
            fallback={ctrl.defaults[0]}
            onTeam={ctrl.setTeam}
          />
        )}
        {ctrl.error && (
          <div className={styles.errorWrap}>
            <ErrorBox error={ctrl.error} />
          </div>
        )}
      </div>
    </div>
  );
}
