// What an agent may do without asking (crates/core/src/driver.rs `PermissionPolicy`, set through
// `POST /v1/agents/{key}/settings`): its own choice, or none — follow the run, else the default.

import type { JsonValue } from "@bindings/serde_json/JsonValue";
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

/** The wire value in the hub's agent list, reported only for the resolved native Cursor driver. */
export type CursorMcpStatus = NonNullable<ListAgentsResponse["agents"][number]["cursor_mcp"]>;
