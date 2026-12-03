import { Fragment, type ComponentProps, type KeyboardEvent, type ReactNode, type RefObject } from "react";
import { useAutoHeight } from "../lib/autoHeight";
import type { useHeld } from "../lib/useHeld";
import { HeldFiles } from "./Attachments";
import { Icon } from "./Marks";
import styles from "./Composer.module.css";

type DraftFiles = Pick<ReturnType<typeof useHeld>, "held" | "remove" | "onPaste" | "onDrop" | "onDragOver">;
type InputMenu = {
  menu: ReactNode;
  sync: () => void;
  onKeyDown: (event: KeyboardEvent<HTMLTextAreaElement>) => boolean;
};
type PrimaryAction = Pick<ComponentProps<"button">, "disabled" | "onClick" | "title" | "aria-label"> & {
  stop?: boolean;
};

export function ComposerAction({ stop, ...buttonProps }: PrimaryAction) {
  return (
    <button type="button" className={`primary send ${styles.send}`} {...buttonProps}>
      <Icon name={stop ? "stop" : "send"} size={stop ? 14 : 16} />
    </button>
  );
}

/** Shared input surface. The caller owns the draft and decides what the primary action does. */
export function Composer({
  inputRef,
  value,
  onChange,
  onKeyDown,
  menus,
  files,
  draftNote,
  placeholder,
  autoFocus,
  inputProps,
  leading,
  trailing,
  action,
  status,
  className,
}: {
  inputRef: RefObject<HTMLTextAreaElement | null>;
  value: string;
  onChange: (value: string) => void;
  onKeyDown: (event: KeyboardEvent<HTMLTextAreaElement>) => void;
  menus: InputMenu[];
  files: DraftFiles;
  draftNote?: string;
  placeholder: string;
  autoFocus?: boolean;
  inputProps?: Pick<ComponentProps<"textarea">, "role" | "aria-expanded" | "aria-controls" | "aria-activedescendant" | "aria-autocomplete" | "title">;
  leading: ReactNode;
  trailing?: ReactNode;
  action: ReactNode;
  status?: ReactNode;
  className?: string;
}) {
  useAutoHeight(inputRef, 240, [value]);
  const syncMenus = () => menus.forEach((menu) => menu.sync());
  const hasExtras = !!(files.held.length || draftNote || status);
  return (
    <div className={`composer ${styles.card} ${hasExtras ? styles.withExtras : ""} ${className ?? ""}`} onDrop={files.onDrop} onDragOver={files.onDragOver}>
      {menus.map((menu, index) => <Fragment key={index}>{menu.menu}</Fragment>)}
      {hasExtras && (
        <div className={styles.extras}>
          <HeldFiles files={files.held} onRemove={files.remove} />
          {draftNote && <div className="small dim">{draftNote}</div>}
          {status}
        </div>
      )}
      <textarea
        {...inputProps}
        ref={inputRef}
        className={styles.input}
        rows={1}
        value={value}
        onChange={(event) => {
          onChange(event.target.value);
          syncMenus();
        }}
        onClick={syncMenus}
        onKeyDown={(event) => {
          if (!menus.some((menu) => menu.onKeyDown(event))) onKeyDown(event);
        }}
        onPaste={files.onPaste}
        placeholder={placeholder}
        autoFocus={autoFocus}
      />
      <div className={`bar ${styles.bar}`}>
        <div className={styles.leading}>{leading}</div>
        <div className={styles.trailing}>
          {trailing}
          {action}
        </div>
      </div>
    </div>
  );
}
