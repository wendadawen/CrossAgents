import type { Agent } from "@bindings/Agent";
import { prettyModel } from "./models.ts";
import { relationText } from "./relations.ts";

export type VendorId = "claude" | "codex" | "codebuddy" | "antigravity" | "cursor" | "gemini" | "qoder" | "other";

/** Which vendor runs a plugin (or account provider). */
export function vendorOf(plugin: string): VendorId {
  const p = plugin.toLowerCase();
  if (p.startsWith("claude")) return "claude";
  if (p.startsWith("codex")) return "codex";
  if (p.startsWith("codebuddy")) return "codebuddy";
  if (p.startsWith("antigravity")) return "antigravity";
  if (p.startsWith("cursor")) return "cursor";
  if (p.startsWith("gemini")) return "gemini";
  if (p.startsWith("qoder")) return "qoder";
  return "other";
}

const VENDOR_DISPLAY: Record<Exclude<VendorId, "other">, string> = {
  claude: "Claude",
  codex: "Codex",
  codebuddy: "CodeBuddy",
  antigravity: "Antigravity",
  cursor: "Cursor",
  gemini: "Gemini",
  qoder: "Qoder",
};

/** "Claude", "Codex", "CodeBuddy", "Qoder", or the plugin's own name. */
export function vendorName(plugin: string): string {
  const v = vendorOf(plugin);
  return v === "other" ? plugin : VENDOR_DISPLAY[v];
}

/** What sits under an agent's name: the model it runs on, else the vendor. */
export const agentModel = (agent: Agent): string => (agent.model ? prettyModel(agent.model) : vendorName(agent.plugin));

/** 「Mira 2 · opus · 空闲」: who the session is, the model, and what it is doing now. */
export function agentLine(agent: Agent): string {
  return [agent.name, agentModel(agent), relationText(agent)].filter(Boolean).join(" · ");
}
