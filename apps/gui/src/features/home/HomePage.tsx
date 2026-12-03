import { t } from "../../lib/i18n";
import { usePlatform } from "../../platform";
import { replaceNavigate } from "../../state/router";
import { ErrorBox } from "../../ui";
import { useAutoHeight } from "../../lib/autoHeight";
import { RemoteDirPicker } from "../../ui/RemoteDirPicker";
import styles from "./Home.module.css";
import { HomeComposer } from "./HomeComposer";
import { HomeHero } from "./HomeHero";
import { HomeWorkOptions } from "./HomeWorkOptions";
import { useHomeController } from "./useHomeController";

/**
 * Start page, quiet like Claude Code's: a greeting and one composer. Where (a workspace) and
 * who leads (a model) are chips in the composer. Picking a model is enough: the page creates
 * the Leader and the team on it, and the Leader recruits the rest itself.
 * Everything else waits behind the options button.
 */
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

  useAutoHeight(ctrl.textareaRef, 320, [ctrl.request]);
  const cursorLead = ctrl.mode === "run" && ctrl.pluginsData?.some(
    (plugin) => plugin.name === ctrl.lead?.plugin && plugin.driver === "cursor-native",
  );

  const dirPicker = ctrl.dirPickerOpen ? (
    <RemoteDirPicker
      label={ctrl.browseTargetLabel}
      os={ctrl.browseTargetOs}
      initialPath={ctrl.browseInitialPath}
      onSelect={ctrl.pickRemoteDir}
      onClose={() => ctrl.setDirPickerOpen(false)}
    />
  ) : null;

  return (
    <div className={`page ca-home-page ${styles.page}`}>
      <div className={`page-inner home ca-home ${styles.home}`}>
        <HomeHero greeting={t("home.greeting")} />
        <HomeComposer
          narrow={narrow}
          touch={touch}
          mode={ctrl.mode}
          onModeChange={ctrl.setMode}
          request={ctrl.request}
          onRequestChange={ctrl.setRequest}
          textareaRef={ctrl.textareaRef}
          onKeyDown={(e) => ctrl.mention.onKeyDown(e) || ctrl.onKey(e)}
          onSyncMention={ctrl.mention.sync}
          mentionMenu={ctrl.mention.menu}
          heldFiles={ctrl.files.held}
          onRemoveFile={ctrl.files.remove}
          onPaste={ctrl.files.onPaste}
          onDrop={ctrl.files.onDrop}
          onDragOver={ctrl.files.onDragOver}
          filesPicker={ctrl.files.picker}
          draftNote={ctrl.draftNote}
          pathEntry={ctrl.pathEntry}
          manualPath={ctrl.manualPath}
          onManualPathChange={ctrl.setManualPath}
          onUseManualPath={ctrl.useManualPath}
          onOpenDirPicker={() => ctrl.setDirPickerOpen(true)}
          onClosePathEntry={() => ctrl.setPathEntry(false)}
          manualPathPlaceholder={ctrl.manualLabels.placeholder}
          manualPathAriaLabel={ctrl.manualLabels.ariaLabel}
          dirPicker={dirPicker}
          chatModel={ctrl.chatModel}
          lead={ctrl.lead}
          chatItems={ctrl.chatItems}
          leadItems={ctrl.leadItems}
          chipLabel={ctrl.chipLabel}
          choiceLabel={ctrl.choiceLabel}
          reasoning={ctrl.reasoning}
          reasoningTitle={ctrl.reasoning ? ` · ${ctrl.reasoning}` : ""}
          effortFooter={ctrl.effortFooter}
          modelOpenSignal={ctrl.modelOpenSignal}
          wsItems={ctrl.wsItems}
          wsLabel={ctrl.wsLabel}
          wsDotClass={ctrl.wsLabel ? ctrl.wsDot : undefined}
          wsTitle={ctrl.folder ?? ctrl.current?.path ?? ctrl.fallbackScopePath ?? (ctrl.mode === "chat" ? t("home.noProjectHint") : "团队在这个项目里做")}
          chatPermLabel={ctrl.chatPermNow.short}
          chatPermTitle={`${t("home.permission")} · ${ctrl.chatPermNow.label}：${ctrl.chatPermNow.hint}`}
          chatPermItems={ctrl.chatPermItems}
          showWorktreeToggle={ctrl.showWorktreeToggle}
          chatWorktree={ctrl.chatWorktree}
          onChatWorktreeChange={ctrl.setChatWorktree}
          presetLabel={ctrl.presetNow.label}
          presetTitle={`托管 · ${ctrl.presetNow.hint}`}
          presetItems={ctrl.presetItems}
          options={ctrl.options}
          onToggleOptions={() => ctrl.setOptions(!ctrl.options)}
          ready={ctrl.ready}
          onSubmit={() => void ctrl.submit()}
        />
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
            permission={ctrl.workPerm ?? null}
            onPermission={ctrl.setWorkPerm}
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
