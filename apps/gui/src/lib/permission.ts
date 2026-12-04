// What an agent may do without asking (crates/core/src/driver.rs `PermissionPolicy`, set through
// `POST /v1/agents/{key}/settings`): its own choice, or none — follow the run, else the default.

import type { JsonValue } from "@bindings/serde_json/JsonValue";
import type { DeviceOs } from "@bindings/DeviceOs";
import type { Work } from "@bindings/Work";
import type { PermissionPolicy } from "@bindings/PermissionPolicy";
import type { ListAgentsResponse } from "@bindings/ListAgentsResponse";

/** The agent's own permission; `null` follows the round / the plugin's default. */
export type PermissionChoice = PermissionPolicy | null;

/** Convert the persisted work setting into the shared control's choice. */
export function teamPermissionChoice(value: Work["team_permission"]): PermissionChoice | "unconfirmed" {
  return value === null ? "unconfirmed" : value === "default" ? null : value;
}

/** A new work always records an explicit choice, including following the default. */
export function teamPermissionValue(choice: PermissionChoice): NonNullable<Work["team_permission"]> {
  return choice ?? "default";
}

/** The four choices as the settings form lists them, each with its one line. `short` is for a
 * narrow control (the composer, a planned task) where the whole sentence would not fit. */
export const PERMISSION_OPTIONS: { value: PermissionChoice; label: string; short: string; hint: string }[] = [
  { value: null, label: "跟随默认", short: "跟随默认", hint: "不单独设置：按当前任务策略或插件默认处理" },
  { value: "guard", label: "危险操作要我确认", short: "要我确认", hint: "危险命令或改动都先问过你，再决定做不做" },
  { value: "bypass", label: "自动执行", short: "自动执行", hint: "危险操作直接执行，不再问你" },
  { value: "deny", label: "拒绝", short: "拒绝", hint: "危险操作一律拒绝，它只能做安全的" },
];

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

/**
 * The `config` of a createAgent body with this choice stored: the same field the settings
 * form writes. 跟随 stores nothing, so a template's own permission is dropped rather than
 * inherited by the new agent.
 */
export function configWithPermission(config: unknown, choice: PermissionChoice): Record<string, JsonValue> {
  const next: Record<string, JsonValue> =
    config && typeof config === "object" && !Array.isArray(config) ? { ...(config as Record<string, JsonValue>) } : {};
  if (choice === null) delete next.permission;
  else next.permission = choice;
  return next;
}

/** `config.permission`, or null when it was never set (or holds something unknown). */
export function permissionOf(agent: { config?: unknown }): PermissionChoice {
  const value = (agent.config as Record<string, unknown> | null | undefined)?.permission;
  return value === "guard" || value === "bypass" || value === "deny" ? value : null;
}

/**
 * Cursor has no permission prompt on Windows (crates/orchestrator/src/approval.rs
 * `unusable_on_platform`), so the hub refuses to set it to guard there. The GUI greys that
 * choice out with the hub's own sentence instead of letting the save fail.
 */
export const CURSOR_GUARD_REFUSED = "Cursor cannot ask before each action on Windows; set this agent's permission to 自动执行 (bypass)";

/** The host executes the agent, regardless of where the GUI is running. */
export function cursorCannotGuard(cursor: boolean, hostOs: DeviceOs | undefined): boolean {
  return cursor && hostOs === "windows";
}

export type PermissionCapabilities = {
  cursorNative: boolean;
  guardReason?: string;
};

/** The hub also validates the built-in Cursor plugin name when accepting guard. */
export function permissionCapabilities({ hostOs, cursorNative, cursorPlugin = false }: {
  hostOs: DeviceOs | undefined;
  cursorNative: boolean;
  cursorPlugin?: boolean;
}): PermissionCapabilities {
  return {
    cursorNative,
    guardReason: cursorCannotGuard(cursorNative || cursorPlugin, hostOs) ? CURSOR_GUARD_REFUSED : undefined,
  };
}

export type PermissionEditAccess = { allowed: true } | { allowed: false; reason: string };

/** An existing permission setting is an admin operation. */
export function permissionEditAccess(settings: { refused: boolean; reason?: string }): PermissionEditAccess {
  return settings.refused
    ? { allowed: false, reason: `修改权限需要「管理」（admin）级别。${settings.reason ?? ""}` }
    : { allowed: true };
}

/** The hub reports this only for the resolved native Cursor driver. */
export type CursorMcpStatus = NonNullable<ListAgentsResponse["agents"][number]["cursor_mcp"]>;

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
