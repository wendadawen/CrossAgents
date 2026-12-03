import type { ApiError as ApiErrorJson } from "@bindings/ApiError";
import type { ApplyRerun } from "@bindings/ApplyRerun";
import type { QueuedReason } from "@bindings/QueuedReason";
import { refusalHint } from "./errors.ts";
import { noteForbidden } from "./features.ts";
import { sendBridgeRequest } from "../platform/bridge.ts";

/**
 * Whose files a path is relative to: a session's working directory, a run's integration
 * checkout, or a task's worktree.
 */
export type FileScope =
  | { kind: "agent"; agent: string }
  | { kind: "run"; run: string }
  | { kind: "task"; run: string; task: string };

/** The API prefix of a scope, e.g. `/v1/runs/0193-abc/tasks/auth`. */
export function scopePath(scope: FileScope): string {
  switch (scope.kind) {
    case "agent":
      return `/v1/agents/${encodeURIComponent(scope.agent)}`;
    case "run":
      return `/v1/runs/${encodeURIComponent(scope.run)}`;
    case "task":
      return `/v1/runs/${encodeURIComponent(scope.run)}/tasks/${encodeURIComponent(scope.task)}`;
  }
}

/** A stable key for a scope, for caches. */
export function scopeKey(scope: FileScope): string {
  return scopePath(scope);
}

export class ApiError extends Error {
  /** HTTP status; 0 when the hub could not be reached, or the request's fate is unknown. */
  status: number;
  code: string;
  /** Why a message was refused, when the error is about delivering one. */
  reason?: QueuedReason;
  /** The files in the way, when the conflict is about a directory's changes (deleting a run
   * whose checkout has uncommitted work). */
  files: string[];
  constructor(status: number, code: string, message: string, files: string[] = [], reason?: QueuedReason) {
    super(message);
    this.status = status;
    this.code = code;
    this.files = files;
    this.reason = reason;
  }
}

export type HttpMethod = "GET" | "POST" | "PUT" | "DELETE";

/** A transport failure the main process answered with: `status` 0 and an API error body. */
const TRANSPORT_STATUS = 0;

function errorFromBody(status: number, body: string): ApiError {
  let parsed: ApiErrorJson | undefined;
  try {
    parsed = JSON.parse(body);
  } catch {
    // Not an API error body.
  }
  return new ApiError(
    status,
    parsed?.error.code ?? (status === TRANSPORT_STATUS ? "unreachable" : "http"),
    parsed?.error.message ?? (body || `HTTP ${status}`),
    parsed?.error.files ?? [],
    parsed?.error.reason,
  );
}

async function send(method: HttpMethod, path: string, body?: unknown): Promise<{ status: number; body: string }> {
  const json = body === undefined ? null : JSON.stringify(body);
  const pending = sendBridgeRequest(method, path, json);
  if (pending) {
    let reply: { status: number; body: string };
    try {
      reply = await pending;
    } catch (err) {
      throw new ApiError(0, "unreachable", err instanceof Error ? err.message : String(err));
    }
    if (reply.status === TRANSPORT_STATUS) throw errorFromBody(reply.status, reply.body);
    return reply;
  }
  let response: Response;
  try {
    response = await fetch(path, {
      method,
      headers: json === null ? {} : { "content-type": "application/json" },
      body: json,
    });
  } catch (err) {
    throw new ApiError(0, "unreachable", String(err));
  }
  return { status: response.status, body: await response.text() };
}

/** Why requests are refused (the hub speaks another API version, see hub.ts); `/v1/info` still goes, to check again. */
let refusal: string | undefined;

export function refuseRequests(reason: string | undefined) {
  refusal = reason;
}

export async function request<T>(method: HttpMethod, path: string, body?: unknown): Promise<T> {
  if (refusal && path !== "/v1/info") throw new ApiError(0, "version_mismatch", refusal);
  const response = await send(method, path, body);
  if (response.status >= 400) {
    const error = errorFromBody(response.status, response.body);
    if (response.status === 403) noteForbidden(method, path, error.message);
    throw error;
  }
  return (response.body ? JSON.parse(response.body) : undefined) as T;
}

export function errorText(err: unknown): string {
  const msg = err instanceof Error ? err.message : String(err);
  if (/error sending request|timed out|timeout/i.test(msg)) {
    return "请求超时或服务响应过慢，请稍后重试";
  }
  if (/connection refused|failed to fetch|networkerror/i.test(msg)) {
    return "无法连接到 Hub 服务，请检查服务是否正在运行";
  }
  return refusalHint(msg) ?? msg;
}

export type IntegrationStatus = { outcome: string; snapshot?: string; integration?: string; applied?: string | null; diff?: string };
export type ApplyReport = { outcome: string; reason?: string; detail?: string; files?: string[]; own_changes?: string[]; note?: string; rerun?: ApplyRerun | null };
