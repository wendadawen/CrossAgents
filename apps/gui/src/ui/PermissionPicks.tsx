import type { RefObject } from "react";
import type { PermissionPolicy } from "@bindings/PermissionPolicy";
import { useOperation } from "../lib/features";
import { CURSOR_GUARD_REFUSED, PERMISSION_OPTIONS, cursorCannotGuard, cursorMcpPermissionHint, onWindows, permissionHint, type PermissionChoice } from "../lib/permission";
import { InfoTip } from "./InfoTip";
import type { MenuItem } from "./Menu";
import styles from "./PermissionPicks.module.css";

/** Menu items for inline permission selection inside a composer ChipMenu. */
export function permissionMenuItems({
  value,
  onChange,
  plugin,
  cursorNative = false,
  header = "权限",
}: {
  value: PermissionChoice;
  onChange: (choice: PermissionChoice) => void;
  plugin?: string;
  cursorNative?: boolean;
  header?: string;
}): MenuItem[] {
  const blocked = cursorNative ? onWindows() : cursorCannotGuard({ plugin });
  return [
    { kind: "header", key: "permission", label: header },
    ...PERMISSION_OPTIONS.map((option): MenuItem => {
      const cursorOff = option.value === "guard" && blocked;
      const tip = cursorOff ? CURSOR_GUARD_REFUSED : permissionHint(option.value, cursorNative);
      return {
        kind: "item",
        key: `perm:${option.value ?? "default"}`,
        label: option.short,
        tip: cursorOff ? undefined : tip,
        disabledReason: cursorOff ? tip : undefined,
        searchText: `${option.label} ${option.short}`,
        disabled: cursorOff,
        on: option.value === value,
        onPick: () => onChange(option.value),
      };
    }),
  ];
}

/**
 * 「危险操作怎么处理」, shared by the Agents editor, the start page and a planned task
 * (docs/tasks/perm-hub). `stack` is the editor's radio list with each choice's line; `compact`
 * is a select for the places that only have room for a chip. Cursor on Windows cannot ask
 * before each action, so 「要我确认」 is disabled there with the hub's own reason.
 */
export function PermissionPicks({
  value,
  onChange,
  plugin,
  cursorNative,
  cursorWarning,
  variant = "stack",
  label = "权限",
  disabled = false,
  groupRef,
  radioName = "permission",
}: {
  value: PermissionChoice | "mixed";
  onChange: (choice: PermissionChoice) => void;
  /** The agent (or the plugin a new agent would run on): Cursor on Windows cannot guard. */
  plugin?: string;
  /** Resolved driver or a draft containing at least one native Cursor teammate. */
  cursorNative?: boolean;
  /** A stored session's particular limitation (for example, a headless conversation). */
  cursorWarning?: string;
  variant?: "stack" | "compact";
  label?: string;
  disabled?: boolean;
  groupRef?: RefObject<HTMLDivElement | null>;
  radioName?: string;
}) {
  const cursor = cursorNative ?? plugin === "cursor";
  const blocked = cursor && onWindows();
  // Since #retier the setting is admin (access.rs): a write device's 403 greys the picker and
  // says which level is missing, instead of failing when the form is saved.
  const settings = useOperation("agent.settings");
  const denied = settings.refused ? `改 agent 的设置需要「管理」（admin）级别，这个凭据不够。hub 说：${settings.reason}` : undefined;
  const off = disabled || !!denied;
  const cursorDetail = cursor && (value !== "mixed" || cursorWarning)
    ? cursorWarning ?? cursorMcpPermissionHint(value === "mixed" ? null : value)
    : undefined;
  const detail = [denied, blocked ? CURSOR_GUARD_REFUSED : undefined, cursorDetail].filter(Boolean).join("\n");

  if (variant === "compact") {
    return (
      <span className="permission-compact">
        <select
          aria-label={label}
          title={denied ?? (blocked ? CURSOR_GUARD_REFUSED : value === "mixed" ? "队员权限不一致，选择一个可统一应用" : permissionHint(value, cursor))}
          value={value ?? ""}
          disabled={off}
          onChange={(e) => onChange(e.target.value === "" ? null : (e.target.value as PermissionPolicy))}
        >
          {value === "mixed" && (
            <option value="mixed" disabled>
              不一致
            </option>
          )}
          {PERMISSION_OPTIONS.map((option) => {
            const cursorOff = option.value === "guard" && blocked;
            return (
              <option
                key={option.value ?? "default"}
                value={option.value ?? ""}
                disabled={cursorOff}
                title={cursorOff ? CURSOR_GUARD_REFUSED : permissionHint(option.value, cursor)}
              >
                {option.short}
              </option>
            );
          })}
        </select>
        {cursorDetail && <span className="chip small warn">{value === "bypass" && !cursorWarning ? "ACP 无同等沙箱" : "MCP 受限"}</span>}
        {detail && <InfoTip text={detail} />}
      </span>
    );
  }
  return (
    <div className={`permission-picks ${styles.picks}`} role="radiogroup" aria-label={label} ref={groupRef}>
      {(denied || blocked) && <span className="setting-hint">
        {denied ? "需要管理权限" : "部分选项不可用"} <InfoTip text={denied ?? CURSOR_GUARD_REFUSED} />
      </span>}
      {PERMISSION_OPTIONS.map((option) => {
        const cursorOff = option.value === "guard" && blocked;
        const why = cursorOff ? CURSOR_GUARD_REFUSED : permissionHint(option.value, cursor);
        return (
          <label
            key={option.value ?? "default"}
            className={`field-check ${styles.choice} ${cursorOff || off ? styles.choiceDisabled : ""}`.trim()}
            title={why}
            aria-disabled={cursorOff || off || undefined}
          >
            <input
              type="radio"
              name={radioName}
              checked={value === option.value}
              disabled={cursorOff || off}
              onChange={() => onChange(option.value)}
            />
            <span>{option.label}</span>
          </label>
        );
      })}
    </div>
  );
}
