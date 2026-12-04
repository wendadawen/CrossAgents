import type { RefObject } from "react";
import { PERMISSION_OPTIONS, type PermissionChoice } from "../lib/permission";
import { cursorMcpPermissionHint, permissionHint, type PermissionCapabilities, type PermissionEditAccess } from "../lib/permissionCapabilities";
import { InfoTip } from "./InfoTip";
import type { MenuItem } from "./Menu";
import styles from "./PermissionPicks.module.css";

/** Menu items for inline permission selection inside a composer ChipMenu. */
export function permissionMenuItems({
  value,
  onChange,
  capabilities,
  header = "权限",
}: {
  value: PermissionChoice;
  onChange: (choice: PermissionChoice) => void;
  capabilities: PermissionCapabilities;
  header?: string;
}): MenuItem[] {
  const { cursorNative, guardReason } = capabilities;
  return [
    { kind: "header", key: "permission", label: header },
    ...PERMISSION_OPTIONS.map((option): MenuItem => {
      const cursorOff = option.value === "guard" && !!guardReason;
      return {
        kind: "item",
        key: `perm:${option.value ?? "default"}`,
        label: option.short,
        tip: cursorOff ? undefined : permissionHint(option.value, cursorNative),
        disabledReason: cursorOff ? guardReason : undefined,
        searchText: `${option.label} ${option.short}`,
        disabled: cursorOff,
        on: option.value === value,
        onPick: () => onChange(option.value),
      };
    }),
  ];
}

/**
 * 「危险操作怎么处理」, shared by the start page and the work group
 * (docs/tasks/perm-hub). `stack` is the editor's radio list with each choice's line; `compact`
 * is a select for the places that only have room for a chip. Cursor on Windows cannot ask
 * before each action, so 「要我确认」 is disabled there with the hub's own reason.
 */
export function PermissionPicks({
  value,
  onChange,
  capabilities,
  access,
  cursorWarning,
  variant = "stack",
  label = "权限",
  disabled = false,
  groupRef,
  radioName = "permission",
}: {
  value: PermissionChoice | "unconfirmed";
  onChange: (choice: PermissionChoice) => void;
  capabilities: PermissionCapabilities;
  access: PermissionEditAccess;
  /** A stored session's particular limitation (for example, a headless conversation). */
  cursorWarning?: string;
  variant?: "stack" | "compact";
  label?: string;
  disabled?: boolean;
  groupRef?: RefObject<HTMLDivElement | null>;
  radioName?: string;
}) {
  const { cursorNative, guardReason } = capabilities;
  const denied = access.allowed ? undefined : access.reason;
  const off = disabled || !access.allowed;
  const hint = denied ?? guardReason;
  const cursorDetail = cursorNative && (value !== "unconfirmed" || cursorWarning)
    ? cursorWarning ?? cursorMcpPermissionHint(value === "unconfirmed" ? null : value)
    : undefined;
  const detail = [denied, guardReason, cursorDetail].filter(Boolean).join("\n");

  if (variant === "compact") {
    return (
      <span className="permission-compact">
        <select
          aria-label={label}
          title={denied ?? guardReason ?? (value === "unconfirmed" ? "队员权限尚未统一，请选择" : permissionHint(value, cursorNative))}
          value={value ?? ""}
          disabled={off}
          onChange={(e) => {
            const option = PERMISSION_OPTIONS.find((choice) => (choice.value ?? "") === e.target.value);
            if (option) onChange(option.value);
          }}
        >
          {value === "unconfirmed" && (
            <option value="unconfirmed" disabled>
              未统一，请选择
            </option>
          )}
          {PERMISSION_OPTIONS.map((option) => {
            const cursorOff = option.value === "guard" && !!guardReason;
            return (
              <option
                key={option.value ?? "default"}
                value={option.value ?? ""}
                disabled={cursorOff}
                title={cursorOff ? guardReason : permissionHint(option.value, cursorNative)}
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
      {hint && <span className="setting-hint">
        {denied ? "需要管理权限" : "部分选项不可用"} <InfoTip text={hint} />
      </span>}
      {PERMISSION_OPTIONS.map((option) => {
        const cursorOff = option.value === "guard" && !!guardReason;
        const why = cursorOff ? guardReason : permissionHint(option.value, cursorNative);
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
