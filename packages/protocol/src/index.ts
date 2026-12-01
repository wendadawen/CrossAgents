// Pure TypeScript protocol contract shared across desktop, mobile, web, and hub clients.
// Zero React, DOM, Tauri, or app-shell dependencies.

export const PROTOCOL_PREFIX = "/v1/" as const;

export const SUPPORTED_RPC_METHODS = ["GET", "POST", "PUT", "PATCH", "DELETE"] as const;

export type ApiMethod = (typeof SUPPORTED_RPC_METHODS)[number];

export type HubRouteAccessLevel = "read" | "write" | "admin";

export interface HubRouteSpec {
  readonly method: ApiMethod;
  readonly path: string;
  readonly level: HubRouteAccessLevel;
  readonly note?: string;
}

export function isSupportedRpcMethod(method: string): method is ApiMethod {
  return (SUPPORTED_RPC_METHODS as readonly string[]).includes(method);
}

export function isProtocolPath(path: string): boolean {
  return path.startsWith(PROTOCOL_PREFIX);
}

export type { Account } from "../../../bindings/Account.ts";
export type { AccountQuota } from "../../../bindings/AccountQuota.ts";
export type { Agent } from "../../../bindings/Agent.ts";
export type { AgentId } from "../../../bindings/AgentId.ts";
export type { AgentProfile } from "../../../bindings/AgentProfile.ts";
export type { Capabilities } from "../../../bindings/Capabilities.ts";
export type { CliInfo } from "../../../bindings/CliInfo.ts";
export type { CreateAgentRequest } from "../../../bindings/CreateAgentRequest.ts";
export type { DriverKind } from "../../../bindings/DriverKind.ts";
export type { Event } from "../../../bindings/Event.ts";
export type { ModelInfo } from "../../../bindings/ModelInfo.ts";
export type { ModelSelection } from "../../../bindings/ModelSelection.ts";
export type { ModelSpeed } from "../../../bindings/ModelSpeed.ts";
export type { PluginInfo } from "../../../bindings/PluginInfo.ts";
export type { Run } from "../../../bindings/Run.ts";
export type { RunId } from "../../../bindings/RunId.ts";
export type { WorkDetail } from "../../../bindings/WorkDetail.ts";
export type { WorkId } from "../../../bindings/WorkId.ts";
