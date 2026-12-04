import type { Hold } from "../../lib/browserControl.ts";
import { browserUrl, pageName } from "./model.ts";

/** Message returned to an agent when a person has taken over the tab. */
export const HUMAN_CONTROL = "human_control: 这个标签正由人接管，等人点「交还」后再试";

export type BrowserRequest = {
  id: string;
  tool: string;
  input: Record<string, unknown>;
  agent: string;
  agentId: string;
};

type TabSummary = {
  tab: string;
  url: string;
  title: string;
  controlled_by_human: boolean;
};

/** Validates and extracts a 1-based element ref from agent tool input. */
export function refOf(value: unknown): number {
  const ref = Number(value);
  if (!Number.isInteger(ref) || ref < 1) {
    throw new Error("ref 要是正整数（先 browser_snapshot 拿 ref）");
  }
  return ref;
}

/** Parses a hub `browser.request` event payload into a typed BrowserRequest, or null. */
export function parseBrowserRequest(event: unknown): BrowserRequest | null {
  const e = event as { type?: unknown; data?: unknown } | null | undefined;
  if (e?.type !== "browser.request" || !e.data) return null;
  const d = e.data as { id?: unknown; tool?: unknown; input?: unknown; agent?: { id?: unknown; name?: unknown } };
  if (typeof d.id !== "string" || typeof d.tool !== "string" || typeof d.agent?.id !== "string" || !d.agent.id) return null;
  return {
    id: d.id,
    tool: d.tool,
    input: d.input && typeof d.input === "object" ? (d.input as Record<string, unknown>) : {},
    agent: typeof d.agent?.name === "string" ? d.agent.name : "agent",
    agentId: d.agent.id,
  };
}

/** Resolves `browser_open` target URL from either `input.url` or `input.path` via `fileUrl`. */
export async function resolveRequestedUrl(
  input: Record<string, unknown>,
  resolveFileUrl: (path: string) => Promise<string>,
): Promise<string> {
  const raw =
    typeof input.url === "string" && input.url
      ? input.url
      : typeof input.path === "string" && input.path
        ? await resolveFileUrl(input.path)
        : "";
  if (!raw) throw new Error("browser_open 要给 url 或 path");
  return browserUrl(raw) ?? raw;
}

/** Summarizes a browser page for `browser_tabs` tool output. */
export const tabInfoOf = (page: { id: string; url: string; title: string; controller: Hold | null }): TabSummary => ({
  tab: page.id,
  url: page.url,
  title: pageName(page),
  controlled_by_human: page.controller?.kind === "human",
});
