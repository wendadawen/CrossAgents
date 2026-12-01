import type { ClipboardEvent, DragEvent, KeyboardEvent, ReactNode, RefObject } from "react";
import { HeldFiles, type Held } from "../../attach";
import { Icon, VendorMark } from "../../components";
import { t } from "../../lib/i18n";
import { isImeEvent } from "../../lib/ime";
import type { Choice } from "../../lib/team";
import { ChipMenu, type MenuItem } from "../../menu";
import { ModelChipLabel } from "../../modelChipLabel";
import { OsIcon } from "../../osIcon";
import styles from "./Home.module.css";
import type { Lead, Mode } from "./model";

export type MachineOs = "windows" | "macos" | "linux" | undefined;

export type HomeComposerProps = {
  narrow: boolean;
  touch: boolean;
  mode: Mode;
  onModeChange: (mode: Mode) => void;
  isRemoteNode: boolean;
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
  nodeItems: MenuItem[];
  nodeLabel: string;
  nodeTitle: string;
  nodeOs: MachineOs;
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
  isRemoteNode,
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
  nodeItems,
  nodeLabel,
  nodeTitle,
  nodeOs,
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
  const modelLabel = (name: string) => <ModelChipLabel name={name} reasoning={reasoning} />;

  // The model and its reasoning, one chip: the menu lists the models, its footer the reasoning.
  const setup = (
    <>
      {mode === "chat" && chatModel && (
        <ChipMenu
          className="chip-model"
          icon={<VendorMark plugin={chatModel.plugin} size={14} />}
          label={modelLabel(chipLabel(chatModel))}
          title={`${t("home.model")} · ${choiceLabel(chatModel)}${reasoningTitle}（Ctrl+Shift+M）`}
          items={chatItems}
          searchable
          footer={effortFooter}
          openSignal={modelOpenSignal}
          up
        />
      )}
      {mode === "run" && lead && (
        <ChipMenu
          className="chip-model"
          icon={<VendorMark plugin={lead.plugin} size={14} />}
          label={modelLabel(chipLabel(lead))}
          title={`${t("home.lead")} · ${choiceLabel(lead)}${reasoningTitle}（Ctrl+Shift+M）`}
          items={leadItems}
          searchable
          footer={effortFooter}
          openSignal={modelOpenSignal}
          up
        />
      )}
    </>
  );

  const optionsButton = (
    <button
      type="button"
      className={`icon-btn options-btn ${options ? "on" : ""}`}
      onClick={onToggleOptions}
      aria-expanded={options}
      title={t("home.options")}
      aria-label={t("home.options")}
    >
      <Icon name="sliders" size={15} />
    </button>
  );

  return (
    <div className={`composer home-composer ${styles.composer}`} onDrop={onDrop} onDragOver={onDragOver}>
      {mentionMenu}
      <HeldFiles files={heldFiles} onRemove={onRemoveFile} />
      {draftNote && <div className="small dim">{draftNote}</div>}
      <textarea
        onPaste={onPaste}
        ref={textareaRef}
        rows={3}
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
        <div className="home-path">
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
            autoFocus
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
      {/* Two parts that keep their place in both modes: the chips a start is set up with
          (as in Cursor's box: 单人 / 团队, the model and its reasoning, where, which
          machine) on the left, scrolling sideways when there is no room; the actions stay
          pinned to the bottom right. */}
      <div className={`bar ${styles.bar}`}>
        <div className={`bar-chips ${styles.chips} ${narrow ? styles.narrow : ""}`}>
          <div className={`v3-seg mode-pick ${styles.mode}`} role="radiogroup" aria-label="方式">
            <button type="button" className={mode === "chat" ? "on" : ""} role="radio" aria-checked={mode === "chat"} onClick={() => onModeChange("chat")} title={t("home.chatHint")}>
              单人
            </button>
            <button
              type="button"
              className={mode === "run" ? "on" : ""}
              role="radio"
              aria-checked={mode === "run"}
              disabled={isRemoteNode}
              onClick={() => onModeChange("run")}
              title={isRemoteNode ? "远程节点只能单人对话，团队请切回中心电脑" : "Leader 拆成任务，分给几个 agent 一起做"}
            >
              团队
            </button>
          </div>
          {setup}
          <ChipMenu
            className={styles.shrink}
            icon={wsDotClass ? <span className={wsDotClass} /> : <Icon name={mode === "chat" ? "chat" : "folder"} size={14} />}
            label={wsLabel ?? t(mode === "chat" ? "home.noProject" : "home.chooseWorkspace")}
            title={wsTitle}
            items={wsItems}
            up
          />
          {nodeItems.length > 0 && (
            <ChipMenu
              className={styles.shrink}
              icon={<OsIcon os={nodeOs} size={14} />}
              label={nodeLabel}
              title={nodeTitle}
              items={nodeItems}
              up
            />
          )}
          {mode === "chat" && (
            <ChipMenu
              className={styles.shrink}
              icon={<Icon name="shield" size={14} />}
              label={chatPermLabel}
              title={chatPermTitle}
              items={chatPermItems}
              up
            />
          )}
          {showWorktreeToggle && (
            <label
              className={`chip-pick ${styles.worktreeChip} ${chatWorktree ? styles.worktreeOn : ""}`}
              title="在独立 Git worktree 中开启，不改动当前分支"
            >
              <input type="checkbox" checked={chatWorktree} onChange={(e) => onChatWorktreeChange(e.target.checked)} />
              <Icon name="branch" size={13} />
              <span>worktree</span>
            </label>
          )}
          {mode === "run" && (
            // How far the group goes alone; each level's sentence is its tooltip.
            <ChipMenu
              className={`chip-preset ${styles.shrink}`}
              icon={<Icon name="rocket" size={14} />}
              label={presetLabel}
              title={presetTitle}
              items={presetItems}
              up
            />
          )}
        </div>
        <div className={`bar-actions ${styles.actions}`}>
          {mode === "run" && optionsButton}
          {filesPicker}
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
  );
}
