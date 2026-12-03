import { useState } from "react";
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
import type { useHomeController } from "./useHomeController";

export function HomeComposer({ ctrl, narrow, touch }: {
  ctrl: ReturnType<typeof useHomeController>;
  narrow: boolean;
  touch: boolean;
}) {
  const canAutoFocus = useAutoFocus();
  const [contextOpen, setContextOpen] = useState(false);
  const teamMode = ctrl.mode === "run";
  const showContext = contextOpen || teamMode;
  const choice = teamMode ? ctrl.lead : ctrl.chatModel;
  const modelShortcut = !narrow && !touch ? `（${shortcut(shortcutPlatform, "Ctrl+Shift+M")}）` : "";
  const workspaceLabel = ctrl.wsLabel ?? t(teamMode ? "home.chooseWorkspace" : "home.noProject");
  const workspaceTitle = ctrl.folder ?? ctrl.current?.path ?? ctrl.fallbackScopePath ?? t("home.noProjectHint");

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
        placeholder={t(teamMode ? "home.runPlaceholder" : "home.placeholder")}
        autoFocus={!touch}
        inputProps={{ title: t("home.chatPlaceholder") }}
        leading={
          <>
            {choice && (
              <ChipMenu
                className="chip-model"
                variant={narrow ? "icon-only" : undefined}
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
        trailing={!teamMode && (
          <button
            type="button"
            className={`ghost icon ${styles.contextButton}`}
            aria-expanded={showContext}
            aria-label="会话设置"
            title={`会话设置 · ${workspaceLabel}`}
            onClick={() => setContextOpen(!showContext)}
          >
            <Icon name="sliders" size={15} />
          </button>
        )}
        action={
          <ComposerAction
            disabled={!ctrl.ready}
            onClick={() => void ctrl.submit()}
            aria-label={t(teamMode ? "home.start" : "home.send")}
            title={t(teamMode ? "home.startHint" : "home.sendHint")}
          />
        }
      />
      {showContext && (
        <div className={styles.contextBar}>
          <ChipMenu
            icon={ctrl.wsLabel ? <span className={ctrl.wsDot} /> : <Icon name={teamMode ? "folder" : "chat"} size={14} />}
            label={workspaceLabel}
            title={workspaceTitle}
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
          <button
            type="button"
            className="ghost small"
            aria-pressed={teamMode}
            onClick={() => {
              ctrl.setMode(teamMode ? "chat" : "run");
              ctrl.setOptions(false);
            }}
          >
            团队
          </button>
          {teamMode && (
            <button
              type="button"
              className="ghost small"
              aria-expanded={ctrl.options}
              onClick={() => ctrl.setOptions(!ctrl.options)}
            >
              {t("home.options")}
            </button>
          )}
        </div>
      )}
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
          <button type="button" className="ghost small" onClick={() => ctrl.setDirPickerOpen(true)}>浏览目录</button>
          <button type="button" className="ghost small" onClick={() => ctrl.setPathEntry(false)}>取消</button>
        </div>
      )}
      {ctrl.dirPickerOpen && (
        <RemoteDirPicker
          label={ctrl.browseTargetLabel}
          os={ctrl.browseTargetOs}
          initialPath={ctrl.browseInitialPath}
          onSelect={ctrl.pickRemoteDir}
          onClose={() => ctrl.setDirPickerOpen(false)}
        />
      )}
    </div>
  );
}
