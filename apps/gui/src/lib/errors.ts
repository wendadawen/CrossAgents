// Shared user-facing error summaries and original diagnostics.

import type { AgentExit } from "@bindings/AgentExit";
import type { QueuedReason } from "@bindings/QueuedReason";
import { isOutcome, outcomeText, reasonText } from "./delivery.ts";

/**
 * A short Chinese hint for a known error, else a short first line or generic heading. `exit` is how the agent's
 * process ended, when that is the error (`agent.exited`): it leads the hint.
 */
export function errorHint(message: string, exit?: AgentExit | null): string {
  const text = errorText(message);
  const known = knownHint(text);
  if (exit) {
    const how = exitHint(exit);
    return known ? `${how}：${known}` : how;
  }
  if (known) return known;
  const first = text.split(/\r?\n/, 1)[0];
  return first && first.length <= 60 ? first : "发生错误";
}

/** A visible summary and the complete diagnostic whenever it contains additional information. */
export function errorPresentation(message: string, exit?: AgentExit | null, summary = errorHint(message, exit)): { summary: string; detail?: string } {
  return message && summary !== message ? { summary, detail: message } : { summary };
}

function errorText(message: string): string {
  return message.replace(/^(?:agent error|conflict):\s*/i, "").trim();
}

type ErrorReason = { message: string; exit?: AgentExit | null };

/** Compare adjacent failures by their known reason and structured exit, or by full unknown text. */
export function sameErrorReason(a: ErrorReason, b: ErrorReason): boolean {
  if (Boolean(a.exit) !== Boolean(b.exit) || a.exit?.cause !== b.exit?.cause || a.exit?.code !== b.exit?.code) return false;
  if (a.message === b.message) return true;
  const cause = proxyFailureKind(errorText(a.message));
  return cause !== undefined && cause === proxyFailureKind(errorText(b.message));
}

/** How the process ended, in words: "进程崩溃了（退出码 3）". */
export function exitHint({ cause, code }: AgentExit): string {
  const how =
    cause === "crashed" ? "进程崩溃了"
    : cause === "killed" ? "进程被停止了"
    : cause === "lost" ? "进程失联了：它所在的运行宿主断开了"
    : cause === "exited" ? "进程自己退出了"
    : "进程退出了";
  return code != null && code !== 0 ? `${how}（退出码 ${code}）` : how;
}

/** A failed delivery, as the API client knows it: an HTTP status, a code, and the hub's words. */
export type DeliveryFailure = {
  /** 0 when the hub never answered. */
  status: number;
  code: string;
  /** Why the hub refused it, when the error is about delivering a message. */
  reason?: QueuedReason;
  message: string;
};

/**
 * A failed delivery in the person's words: the hub's
 * reason code first, then the transport outcome, then the hub's own message run through the
 * agent-error hints. The delivery record preserves the original diagnostic.
 */
export function deliveryHint(failure: DeliveryFailure): string {
  if (failure.reason) return reasonText(failure.reason);
  const code = failure.code;
  if (isOutcome(code)) return outcomeText(code);
  if (code === "version_mismatch") return failure.message;
  return errorHint(failure.message);
}

/** Reads a thrown API error structurally, so this module stays free of the client (api.ts). */
export function deliveryFailure(err: unknown): DeliveryFailure {
  const e = err as { status?: unknown; code?: unknown; reason?: unknown; message?: unknown };
  return {
    status: typeof e?.status === "number" ? e.status : 0,
    code: typeof e?.code === "string" ? e.code : "unknown",
    ...(typeof e?.reason === "string" ? { reason: e.reason as QueuedReason } : {}),
    message: typeof e?.message === "string" ? e.message : String(err),
  };
}

/**
 * The hub's and the desktop client's own English refusals, in Chinese, for any call's error
 * (api.ts errorText). undefined: not one of these, so the message stays as it is.
 */
export function refusalHint(message: string): string | undefined {
  if (/not available in the desktop client|没有放行这个操作/i.test(message)) return "桌面端没有放行这个操作：请更新桌面客户端后再试";
  if (/work title is empty/i.test(message)) return "团队名称不能为空";
  if (/invalid work id/i.test(message)) return "团队编号不对：刷新页面后再试";
  return undefined;
}

const proxyFailureSummaries = {
  cn_guard: "防国内 IP 直连保护已拦截",
  exit_unverified: "代理出口验证失败",
  direct_refused: "代理保护已拦截直连",
  proxy_unreachable: "无法连接代理",
} as const;
type ProxyFailureKind = keyof typeof proxyFailureSummaries;

/** These notices currently carry plain text; use the hub/driver's diagnostic signatures. */
function proxyFailureKind(text: string): ProxyFailureKind | undefined {
  if (/^防国内 IP 直连保护已拦截[：:]/.test(text)) return "cn_guard";
  if (/^代理出口验证失败[：:]/.test(text)) return "exit_unverified";
  if (/^to protect this account, refusing .*bare-IP direct connection:/i.test(text)) return "direct_refused";
  if (/^the proxy \S+ is not usable/i.test(text)) return "proxy_unreachable";
  return undefined;
}

function knownHint(text: string): string | undefined {
  const missing = /cannot start (.+?): (?:program not found|.*cannot find the file|.*No such file)/i.exec(text);
  if (missing) {
    const program = missing[1].split(/[\\/]/).pop() ?? missing[1];
    return `找不到 ${program} 命令：这台电脑没装它的 CLI`;
  }
  if (/CLI is not installed/i.test(text)) return "这台电脑没装它的 CLI";
  const proxyFailure = proxyFailureKind(text);
  if (proxyFailure) return proxyFailureSummaries[proxyFailure];
  if (/not logged in|login required|please (run )?\/?login|\bunauthorized\b|\b(?:HTTP(?:\/\d(?:\.\d)?)?|status(?: code)?)\s*[:=]?\s*401\b/i.test(text)) return "账号没登录或登录已失效";
  return undefined;
}
