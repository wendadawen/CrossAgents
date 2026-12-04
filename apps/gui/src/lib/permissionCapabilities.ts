import type { DeviceOs } from "@bindings/DeviceOs";
import { PERMISSION_OPTIONS, type CursorMcpStatus, type PermissionChoice } from "./permission.ts";

/**
 * Cursor has no permission prompt on Windows (crates/orchestrator/src/approval.rs
 * `unusable_on_platform`), so the hub refuses to set it to guard there. The GUI greys that
 * choice out with the hub's own sentence instead of letting the save fail.
 */
const CURSOR_GUARD_REFUSED = "Cursor cannot ask before each action on Windows; set this agent's permission to 自动执行 (bypass)";

export type PermissionCapabilities = {
  cursorNative: boolean;
  guardReason?: string;
};

/** The host executes the agent. The hub also validates the built-in Cursor plugin name when accepting guard. */
export function permissionCapabilities({ hostOs, cursorNative, cursorPlugin = false }: {
  hostOs: DeviceOs | undefined;
  cursorNative: boolean;
  cursorPlugin?: boolean;
}): PermissionCapabilities {
  return {
    cursorNative,
    guardReason: (cursorNative || cursorPlugin) && hostOs === "windows" ? CURSOR_GUARD_REFUSED : undefined,
  };
}

export type PermissionEditAccess = { allowed: true } | { allowed: false; reason: string };

/** An existing permission setting is an admin operation. */
export function permissionEditAccess(settings: { refused: boolean; reason?: string }): PermissionEditAccess {
  return settings.refused
    ? { allowed: false, reason: `修改权限需要「管理」（admin）级别。${settings.reason ?? ""}` }
    : { allowed: true };
}

/** The one line for a choice, for a tooltip. */
export function permissionHint(choice: PermissionChoice, cursorNative = false): string | undefined {
  const hint = PERMISSION_OPTIONS.find((option) => option.value === choice)?.hint;
  if (!cursorNative || !hint) return hint;
  return `${hint}。 ${cursorMcpPermissionHint(choice)}`;
}

/** Applies to a prospective Cursor permission choice, independent of any login or MCP probe. */
export function cursorMcpPermissionHint(choice: PermissionChoice): string {
  if (choice === "bypass") {
    return "新 Cursor 会话在挂载 MCP 时可用 ACP，ACP 无同等沙箱，旧 headless 会话仍受限。";
  }
  return "Cursor ACP MCP 需要明确选择自动执行，当前选择下调用受限。";
}

export function cursorMcpWarning(
  status: CursorMcpStatus | undefined,
  choice?: PermissionChoice,
  fresh = false,
): string | undefined {
  if (!status) return undefined;
  // A task may start a new conversation and the permission picker is a pending choice.
  // Persisted identities still constrain the next launch unless the task starts fresh.
  const identityRestricted = status === "headless_history" || status === "invalid_acp_id"
    || (status === "acp_resume_restricted" && choice !== "bypass");
  if (choice !== undefined && (fresh || !identityRestricted)) {
    status = choice === "bypass" ? "acp_eligible" : choice === null ? "explicit_bypass_required" : "controlled";
  }
  switch (status) {
    case "controlled":
      return "Cursor 当前受控权限不支持 ACP MCP，headless 沙箱下工具发现后仍可能无法调用。";
    case "explicit_bypass_required":
      return "Cursor ACP MCP 需要明确选择「自动执行」，缺省权限下调用受限。";
    case "headless_history":
      return "Cursor 旧会话仍使用 headless，MCP 调用受限。新会话需明确选择自动执行才可使用 ACP。";
    case "invalid_acp_id":
      return "Cursor ACP 会话 ID 无效，无法按原会话恢复。";
    case "acp_resume_restricted":
      return "已有 Cursor ACP 会话需明确选择自动执行才可恢复。";
    default:
      return undefined;
  }
}
