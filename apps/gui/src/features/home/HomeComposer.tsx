import type { ClipboardEvent, DragEvent, KeyboardEvent, ReactNode, RefObject } from "react";
import type { Held } from "../../lib/useHeld";
import { HeldFiles } from "../../ui/Attachments";
import { Icon, VendorMark } from "../../ui";
import { ChipMenu, type MenuItem } from "../../ui/Menu";
import { t } from "../../lib/i18n";
import { shortcut, shortcutPlatform } from "../../lib/shortcuts";
import { isImeEvent } from "../../lib/ime";
import type { Choice } from "../../lib/team";
import { useAutoFocus } from "../../platform/input";
import { ModelChipLabel } from "../../ui/modelChipLabel";
import styles from "./Home.module.css";
import type { Lead, Mode } from "./model";

export type HomeComposerProps = {
  narrow: boolean;
  touch: boolean;
  mode: Mode;
  onModeChange: (mode: Mode) => void;
  request: string;
  onRequestChange: (value: string) => void;
  textareaRef: RefObject<HTMLTextAreaElement | null>;
  onKeyDown: (e: KeyboardEvent<HTMLTextAreaElement>) => void;
  onSyncMention: () => void;
  mentionMenu: ReactNode;
  heldFiles: Held[];
  onRemoveFile: (index: number) => void;
  onPaste: (e: ClipboardEvent<HTMLTextAreaElement>) => void;
  onDrop: (e: DragEvent<HTMLDivElement>) => void;
  onDragOver: (e: DragEvent<HTMLDivElement>) => void;
  filesPicker: ReactNode;
  draftNote?: string;
  pathEntry: boolean;
  manualPath: string;
  onManualPathChange: (value: string) => void;
  onUseManualPath: () => void;
  onOpenDirPicker: () => void;
  onClosePathEntry: () => void;
  manualPathPlaceholder: string;
  manualPathAriaLabel: string;
  dirPicker: ReactNode;
  chatModel?: Choice;
  lead?: Lead;
  chatItems: MenuItem[];
  leadItems: MenuItem[];
  chipLabel: (choice: Choice) => string;
  choiceLabel: (choice: Choice) => string;
  reasoning: string;
  reasoningTitle: string;
  effortFooter: ReactNode;
  modelOpenSignal: number;
  wsItems: MenuItem[];
  wsLabel?: string;
  wsDotClass?: string;
  wsTitle: string;
  chatPermLabel: string;
  chatPermTitle: string;
  chatPermItems: MenuItem[];
  showWorktreeToggle: boolean;
  chatWorktree: boolean;
  onChatWorktreeChange: (checked: boolean) => void;
  presetLabel: string;
  presetTitle: string;
  presetItems: MenuItem[];
  options: boolean;
  onToggleOptions: () => void;
  ready: boolean;
  onSubmit: () => void;
};

export function HomeComposer({
  narrow,
  touch,
  mode,
  onModeChange,
  request,
  onRequestChange,
  textareaRef,
  onKeyDown,
  onSyncMention,
  mentionMenu,
  heldFiles,
  onRemoveFile,
  onPaste,
  onDrop,
  onDragOver,
  filesPicker,
  draftNote,
  pathEntry,
  manualPath,
  onManualPathChange,
  onUseManualPath,
  onOpenDirPicker,
  onClosePathEntry,
  manualPathPlaceholder,
  manualPathAriaLabel,
  dirPicker,
  chatModel,
  lead,
  chatItems,
  leadItems,
  chipLabel,
  choiceLabel,
  reasoning,
  reasoningTitle,
  effortFooter,
  modelOpenSignal,
  wsItems,
  wsLabel,
  wsDotClass,
  wsTitle,
  chatPermLabel,
  chatPermTitle,
  chatPermItems,
  showWorktreeToggle,
  chatWorktree,
  onChatWorktreeChange,
  presetLabel,
  presetTitle,
  presetItems,
  options,
  onToggleOptions,
  ready,
  onSubmit,
}: HomeComposerProps) {
  const canAutoFocus = useAutoFocus();
  const modelShortcut = !narrow && !touch ? `（${shortcut(shortcutPlatform, "Ctrl+Shift+M")}）` : "";
  const modelLabel = (name: string) => <ModelChipLabel name={name} reasoning={reasoning} />;

  // The model and its reasoning, one quiet borderless menu inside the card's bottom-right.
  const setup = (
    <>
      {mode === "chat" && chatModel && (
        <ChipMenu
          className="chip-model"
          icon={<VendorMark plugin={chatModel.plugin} size={14} />}
          label={modelLabel(chipLabel(chatModel))}
          title={`${t("home.model")} · ${choiceLabel(chatModel)}${reasoningTitle}${modelShortcut}`}
          items={chatItems}
          searchable
          footer={effortFooter}
          openSignal={modelOpenSignal}
          align="right"
          up
        />
      )}
      {mode === "run" && lead && (
        <ChipMenu
          className="chip-model"
          icon={<VendorMark plugin={lead.plugin} size={14} />}
          label={modelLabel(chipLabel(lead))}
          title={`${t("home.lead")} · ${choiceLabel(lead)}${reasoningTitle}${modelShortcut}`}
          items={leadItems}
          searchable
          footer={effortFooter}
          openSignal={modelOpenSignal}
          align="right"
          up
        />
      )}
    </>
  );

  const optionsButton = (
    <button
      type="button"
      className={`icon-btn ${styles.optionsBtn} ${options ? "on" : ""}`}
      onClick={onToggleOptions}
      aria-expanded={options}
      title={t("home.options")}
      aria-label={t("home.options")}
    >
      <Icon name="sliders" size={15} />
    </button>
  );

  return (
    <div className={styles.stack}>
      {/* Quiet borderless context strip above the card (workspace, worktree, permission / hosting). */}
      <div className={styles.contextBar}>
        <ChipMenu
          className={styles.quietChip}
          icon={wsDotClass ? <span className={wsDotClass} /> : <Icon name={mode === "chat" ? "chat" : "folder"} size={14} />}
          label={wsLabel ?? t(mode === "chat" ? "home.noProject" : "home.chooseWorkspace")}
          title={wsTitle}
          items={wsItems}
        />
        {showWorktreeToggle && (
          <label
            className={`${styles.quietToggle} ${chatWorktree ? styles.quietToggleOn : ""}`}
            title="在独立 Git worktree 中开启，不改动当前分支"
          >
            <input type="checkbox" checked={chatWorktree} onChange={(e) => onChatWorktreeChange(e.target.checked)} />
            <Icon name="branch" size={13} />
            <span>worktree</span>
          </label>
        )}
        {mode === "chat" && (
          <ChipMenu
            className={styles.quietChip}
            icon={<Icon name="shield" size={13} />}
            label={chatPermLabel}
            title={chatPermTitle}
            items={chatPermItems}
          />
        )}
        {mode === "run" && (
          <ChipMenu
            className={`chip-preset ${styles.quietChip}`}
            icon={<Icon name="rocket" size={13} />}
            label={presetLabel}
            title={presetTitle}
            items={presetItems}
          />
        )}
      </div>

      {/* Main composer card: textarea + uncluttered bottom bar (attach left; quiet model & send right). */}
      <div className={`composer home-composer ${styles.composer}`} onDrop={onDrop} onDragOver={onDragOver}>
        {mentionMenu}
        <HeldFiles files={heldFiles} onRemove={onRemoveFile} />
        {draftNote && <div className="small dim">{draftNote}</div>}
        <textarea
          onPaste={onPaste}
          ref={textareaRef}
          rows={narrow ? 2 : 3}
          value={request}
          onChange={(e) => {
            onRequestChange(e.target.value);
            onSyncMention();
          }}
          onClick={onSyncMention}
          onKeyDown={onKeyDown}
          placeholder={mode === "chat" ? t("home.placeholder") : t("home.runPlaceholder")}
          title={t("home.chatPlaceholder")}
          autoFocus={!touch}
        />
        {pathEntry && (
          <div className={styles.homePath}>
            <input
              data-field="cwd"
              value={manualPath}
              onChange={(e) => onManualPathChange(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && !isImeEvent(e)) {
                  e.preventDefault();
                  onUseManualPath();
                } else if (e.key === "Escape") onClosePathEntry();
              }}
              placeholder={manualPathPlaceholder}
              aria-label={manualPathAriaLabel}
              autoFocus={canAutoFocus}
            />
            <button type="button" className="primary small" onClick={onUseManualPath} disabled={!manualPath.trim()}>
              用这个路径
            </button>
            <button type="button" className="ghost small" onClick={onOpenDirPicker}>
              浏览目录
            </button>
            <button type="button" className="ghost small" onClick={onClosePathEntry}>
              取消
            </button>
          </div>
        )}
        {dirPicker}
        <div className={`bar ${styles.bar}`}>
          <div className={styles.leftActions}>
            {filesPicker}
            {mode === "run" && optionsButton}
          </div>
          <div className={`bar-actions ${styles.actions}`}>
            <div className={styles.modelPick}>{setup}</div>
            <button
              className={`primary send ${styles.send}`}
              disabled={!ready}
              onClick={onSubmit}
              aria-label={t(mode === "chat" ? "home.send" : "home.start")}
              title={t(mode === "chat" ? "home.sendHint" : "home.startHint")}
            >
              <Icon name="send" size={16} />
            </button>
          </div>
        </div>
      </div>

      {/* Quiet mode pills below the composer card. */}
      <div className={styles.modeRow} role="radiogroup" aria-label="方式">
        <button
          type="button"
          className={`${styles.modePill} ${mode === "chat" ? styles.modePillOn : ""}`}
          role="radio"
          aria-checked={mode === "chat"}
          onClick={() => onModeChange("chat")}
          title={t("home.chatHint")}
        >
          单人
        </button>
        <button
          type="button"
          className={`${styles.modePill} ${mode === "run" ? styles.modePillOn : ""}`}
          role="radio"
          aria-checked={mode === "run"}
          onClick={() => onModeChange("run")}
          title="Leader 拆成任务，分给几个 agent 一起做"
        >
          团队
        </button>
      </div>
    </div>
  );
}
