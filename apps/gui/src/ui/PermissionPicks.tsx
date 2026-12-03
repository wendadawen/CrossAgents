import type { RefObject } from "react";
import type { PermissionPolicy } from "@bindings/PermissionPolicy";
import { useOperation } from "../lib/features";
import { CURSOR_GUARD_REFUSED, PERMISSION_OPTIONS, cursorCannotGuard, cursorMcpPermissionHint, onWindows, permissionHint, type PermissionChoice } from "../lib/permission";
import { usePlugins } from "../state/hub";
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
        label: <span title={tip}>{option.short}</span>,
        sub: tip,
        subDir: "ltr",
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
  const plugins = usePlugins();
  const cursor = cursorNative ?? plugins.data?.some((info) => info.name === plugin && info.driver === "cursor-native") ?? false;
  const blocked = cursor ? onWindows() : cursorCannotGuard({ plugin });
  // Since #retier the setting is admin (access.rs): a write device's 403 greys the picker and
  // says which level is missing, instead of failing when the form is saved.
  const settings = useOperation("agent.settings");
  const denied = settings.refused ? `改 agent 的设置需要「管理」（admin）级别，这个凭据不够。hub 说：${settings.reason}` : undefined;
  const off = disabled || !!denied;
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
                {cursorOff ? `${option.short}（Cursor 不能选）` : option.short}
              </option>
            );
          })}
        </select>
        {/* The reason is visible, not only in the tooltip: a greyed choice alone looks broken. */}
        {denied ? (
          <span className="setting-hint" title={denied}>
            要 admin 级别，这里改不了
          </span>
        ) : (
          blocked && (
            <span className="setting-hint" title={CURSOR_GUARD_REFUSED}>
              Windows 上的 Cursor 不能选「要我确认」
            </span>
          )
        )}
        {cursor && value !== "mixed" && (
          <span className="setting-hint" title={cursorWarning ?? cursorMcpPermissionHint(value)}>
            {value === "bypass" && !cursorWarning ? "Cursor ACP 无同等沙箱" : "Cursor MCP 受限"}
          </span>
        )}
      </span>
    );
  }
  return (
    <div className={`permission-picks ${styles.picks}`} role="radiogroup" aria-label={label} ref={groupRef}>
      {denied && (
        <div className={`setting-hint ${styles.deniedHint}`} title={denied}>
          {denied}
        </div>
      )}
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
