import { useId, useRef, useState } from "react";
import { Icon, VendorMark } from "../../ui";
import { Composer, ComposerAction } from "../../ui/Composer";
import { ChipMenu } from "../../ui/Menu";
import { RemoteDirPicker } from "../../ui/RemoteDirPicker";
import { t } from "../../lib/i18n";
import { shortcut, shortcutPlatform } from "../../lib/shortcuts";
import { isImeEvent } from "../../lib/ime";
import { useAutoFocus } from "../../platform/input";
import { ModelChipLabel } from "../../ui/modelChipLabel";
import styles from "./Home.module.css";
import { HomeWorkOptions } from "./HomeWorkOptions";
import type { useHomeController } from "./useHomeController";

export function HomeComposer({ ctrl, narrow, touch }: {
  ctrl: ReturnType<typeof useHomeController>;
  narrow: boolean;
  touch: boolean;
}) {
  const canAutoFocus = useAutoFocus();
  const [contextOpen, setContextOpen] = useState(false);
  const [optionsOpen, setOptionsOpen] = useState(false);
  const contextId = useId();
  const workspaceTrigger = useRef<HTMLButtonElement>(null);
  const manualBrowseTrigger = useRef<HTMLButtonElement>(null);
  const [manualBrowse, setManualBrowse] = useState(false);
  const teamMode = ctrl.mode === "run";
  const workspaceRequired = teamMode && !ctrl.cwd;
  const toggleContext = () => {
    if (contextOpen) {
      setOptionsOpen(false);
      ctrl.setPathEntry(false);
    }
    setContextOpen(!contextOpen);
  };
  const choice = teamMode ? ctrl.lead : ctrl.chatModel;
  const modelShortcut = !narrow && !touch ? `（${shortcut(shortcutPlatform, "Ctrl+Shift+M")}）` : "";
  const workspaceLabel = ctrl.wsLabel ?? t(teamMode ? "home.chooseWorkspace" : "home.noProject");
  const workspaceTitle = ctrl.folder ?? ctrl.current?.path ?? ctrl.fallbackScopePath ?? t(teamMode ? "home.chooseWorkspace" : "home.noProjectHint");

  return (
    <div className={styles.stack}>
      <Composer
        className="home-composer"
        value={ctrl.request}
        onChange={ctrl.setRequest}
        inputRef={ctrl.textareaRef}
        onKeyDown={ctrl.onKey}
        menus={[ctrl.mention]}
        files={ctrl.files}
        draftNote={ctrl.draftNote}
        placeholder={teamMode ? "项目目标" : "发消息"}
        autoFocus={!touch}
        inputProps={{ title: t(teamMode ? "home.runPlaceholder" : "home.placeholder") }}
        leading={
          <>
            {choice && (
              <ChipMenu
                className="chip-model"
                icon={<VendorMark plugin={choice.plugin} size={14} />}
                label={<ModelChipLabel name={ctrl.chipLabel(choice)} reasoning={ctrl.reasoning} />}
                title={`${t(teamMode ? "home.lead" : "home.model")} · ${ctrl.choiceLabel(choice)}${ctrl.reasoning ? ` · ${ctrl.reasoning}` : ""}${modelShortcut}`}
                items={teamMode ? ctrl.leadItems : ctrl.chatItems}
                searchable
                footer={ctrl.effortFooter}
                openSignal={ctrl.modelOpenSignal}
                up
              />
            )}
            {ctrl.files.picker}
          </>
        }
        trailing={
          <button
            type="button"
            className={`ghost icon ${styles.contextButton}`}
            aria-expanded={contextOpen}
            aria-controls={contextOpen ? contextId : undefined}
            aria-label="会话设置"
            data-mode={teamMode ? "team" : "solo"}
            data-workspace-required={workspaceRequired || undefined}
            title={`会话设置 · ${teamMode ? "团队" : "单会话"} · ${workspaceLabel}`}
            onClick={toggleContext}
          >
            <Icon name={teamMode ? "team" : "sliders"} size={16} />
          </button>
        }
        action={
          <ComposerAction
            disabled={!ctrl.ready}
            onClick={() => void ctrl.submit()}
            aria-label={t(teamMode ? "home.start" : "home.send")}
            title={workspaceRequired ? t("home.chooseWorkspace") : t(teamMode ? "home.startHint" : "home.sendHint")}
          />
        }
      />
      {contextOpen && (
        <div id={contextId} className={styles.contextPanel}>
          <div className={styles.contextRow}>
            <button
              type="button"
              className="ghost small"
              aria-pressed={teamMode}
              onClick={() => {
                ctrl.setMode(teamMode ? "chat" : "run");
                setOptionsOpen(false);
              }}
            >
              团队
            </button>
            <ChipMenu
              icon={ctrl.wsLabel ? <span className={ctrl.wsDot} /> : <Icon name={teamMode ? "folder" : "chat"} size={14} />}
              label={workspaceLabel}
              triggerRef={workspaceTrigger}
              title={workspaceTitle}
              className={workspaceRequired ? styles.requiredWorkspace : undefined}
              items={ctrl.wsItems}
            />
            {ctrl.showWorktreeToggle && (
              <label
                className={`${styles.quietToggle} ${ctrl.chatWorktree ? styles.quietToggleOn : ""}`}
                title="在独立 Git worktree 中开启，不改动当前分支"
              >
                <input type="checkbox" checked={ctrl.chatWorktree} onChange={(e) => ctrl.setChatWorktree(e.target.checked)} />
                <Icon name="branch" size={13} />
                <span>worktree</span>
              </label>
            )}
            {!teamMode && (
              <ChipMenu
                icon={<Icon name="shield" size={13} />}
                label={ctrl.chatPermNow.short}
                title={`${t("home.permission")} · ${ctrl.chatPermNow.label}：${ctrl.chatPermNow.hint}`}
                items={ctrl.chatPermItems}
              />
            )}
            {teamMode && (
              <ChipMenu
                className="chip-preset"
                icon={<Icon name="rocket" size={13} />}
                label={ctrl.presetNow.label}
                title={`托管 · ${ctrl.presetNow.hint}`}
                items={ctrl.presetItems}
              />
            )}
            {teamMode && (
              <button
                type="button"
                className="ghost small"
                aria-expanded={optionsOpen}
                onClick={() => setOptionsOpen(!optionsOpen)}
              >
                {t("home.options")}
              </button>
            )}
          </div>
          {ctrl.pathEntry && (
            <div className={styles.homePath}>
              <input
                data-field="cwd"
                value={ctrl.manualPath}
                onChange={(e) => ctrl.setManualPath(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && !isImeEvent(e)) {
                    e.preventDefault();
                    ctrl.useManualPath();
                  } else if (e.key === "Escape") ctrl.setPathEntry(false);
                }}
                placeholder={ctrl.manualLabels.placeholder}
                aria-label={ctrl.manualLabels.ariaLabel}
                autoFocus={canAutoFocus}
              />
              <button type="button" className="primary small" onClick={ctrl.useManualPath} disabled={!ctrl.manualPath.trim()}>
                用这个路径
              </button>
              <button ref={manualBrowseTrigger} type="button" className="ghost small" onClick={() => { setManualBrowse(true); ctrl.setDirPickerOpen(true); }}>浏览目录</button>
              <button type="button" className="ghost small" onClick={() => ctrl.setPathEntry(false)}>取消</button>
            </div>
          )}
          {teamMode && optionsOpen && (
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
        </div>
      )}
      {ctrl.dirPickerOpen && (
        <RemoteDirPicker
          label={ctrl.browseTargetLabel}
          os={ctrl.browseTargetOs}
          initialPath={ctrl.browseInitialPath}
          returnFocusRef={manualBrowse ? manualBrowseTrigger : workspaceTrigger}
          onSelect={(path) => { setManualBrowse(false); ctrl.pickRemoteDir(path); }}
          onClose={() => { setManualBrowse(false); ctrl.setDirPickerOpen(false); }}
        />
      )}
    </div>
  );
}
