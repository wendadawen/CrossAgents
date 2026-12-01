// Models as people see them, and the agents the start page makes for them. Picking a model in
// the composer is enough to start a run: the page reuses an agent with that plugin, model and
// role in the workspace, or creates one named after the model.

import type { ModelSelection } from "@bindings/ModelSelection";
import type { ModelSpeed } from "@bindings/ModelSpeed";
import { bareModel, familyKeys, modelFamily as familyOf } from "./modelFamily.ts";

/** "claude-opus-4-1" → "Opus 4.1", "gpt-5-codex" → "GPT-5 Codex", "mock-haiku" → "Haiku". */
export function prettyModel(model: string): string {
  const words = model.split(/[-_]/).filter(Boolean);
  if (words[0] === "claude" || words[0] === "mock") words.shift();
  const out: string[] = [];
  for (const w of words) {
    const last = out[out.length - 1];
    // Version digits join with dots: 4 1 → 4.1; "gpt" 5 → GPT-5.
    if (/^\d+$/.test(w) && last && /\d$/.test(last)) out[out.length - 1] = `${last}.${w}`;
    else if (/^\d+$/.test(w) && last === "GPT") out[out.length - 1] = `GPT-${w}`;
    else if (w === "gpt") out.push("GPT");
    else out.push(/^\d/.test(w) ? w : w[0].toUpperCase() + w.slice(1));
  }
  return out.join(" ") || model;
}

/** Vendors whose name is not just their plugin capitalised. */
const VENDOR_LABELS: Record<string, string> = { codebuddy: "CodeBuddy" };

/** "claude" → "Claude", "codebuddy" → "CodeBuddy"; unknown plugins are capitalised. */
export function vendorLabel(plugin: string): string {
  return VENDOR_LABELS[plugin] ?? (plugin ? plugin[0].toUpperCase() + plugin.slice(1) : plugin);
}

/** Gateway words as account metadata writes them: "Tokenhub Deepseek V4.1 Flash", "Ext Glm 5.3". */
const GATEWAY_WORD = /^(tokenhub|ext|azure|bedrock|vertex|openrouter)\s+/i;

/**
 * A model label short enough for a chip (src/views/Home.tsx): a gateway's own word says nothing
 * about the model — the chip's mark already names the vendor — so it goes, and the family's
 * spelling wins over the metadata's. "Tokenhub Deepseek V4.1 Flash" → "DeepSeek V4.1 Flash".
 * A label that is only a gateway word is left as it is. The full label stays in the tooltip.
 */
export function shortModelLabel(label: string): string {
  let text = label.trim();
  for (let m = GATEWAY_WORD.exec(text); m; m = GATEWAY_WORD.exec(text)) text = text.slice(m[0].length).trim();
  if (!text) return label.trim();
  text = text.replace(/\s+/g, " ");
  const family = modelFamily(text);
  const [first, ...rest] = text.split(" ");
  // "Deepseek V4.1 Flash" keeps the family's own capitalisation: "DeepSeek V4.1 Flash".
  return family.key !== "other" && first.toLowerCase() === family.label.toLowerCase() ? [family.label, ...rest].join(" ") : text;
}

/** The login an agent runs on (its config `account`); absent: the vendor's default one. */
export function accountOf(agent: { config: unknown }): string | undefined {
  const v = agent.config && typeof agent.config === "object" ? (agent.config as Record<string, unknown>).account : undefined;
  return typeof v === "string" ? v : undefined;
}

/** The model a new teammate starts on: the vendor's middle tier (a Sonnet) when it has one, else
 *  the Leader's own. Not the smallest tier: the person does not want Haiku-class workers. */
export function workerModelFor(models: string[], lead: string): string {
  return models.find((m) => /sonnet/i.test(m)) ?? lead;
}

/** The group models no family claims; the family table itself lives in lib/modelFamily.ts. */
const OTHER = { key: "other", label: "其他" };

/** "tokenhub_deepseek-v4-flash" → DeepSeek, "hy3-preview" → 混元; anything unknown → 其他. */
export function modelFamily(model: string): { key: string; label: string } {
  const family = familyOf("", model);
  return family ? { key: family.key, label: family.name } : OTHER;
}

/** The first version number in a name: "claude-4.8-opus" → [4, 8], "kimi-k2.7-code" → [2, 7]. */
function versionOf(bare: string): number[] {
  return (bare.match(/\d+(?:\.\d+)*/)?.[0] ?? "").split(".").filter(Boolean).map(Number);
}

/**
 * Newest version first; at the same version by name, and a gateway's copy right after the
 * model itself ("glm-5.3-flash", then "tokenhub_glm-5.3-flash").
 */
function byVersionDesc(a: string, b: string): number {
  const [ba, bb] = [bareModel(a), bareModel(b)];
  const [va, vb] = [versionOf(ba), versionOf(bb)];
  for (let i = 0; i < Math.max(va.length, vb.length); i++) {
    const d = (vb[i] ?? 0) - (va[i] ?? 0);
    if (d) return d;
  }
  return ba.localeCompare(bb, "en") || a.length - b.length || a.localeCompare(b, "en");
}

/** `models` by family, families in a fixed order, 其他 last; each family newest first. */
export function groupModels(models: readonly string[]): { key: string; label: string; models: string[] }[] {
  const groups = new Map<string, { key: string; label: string; models: string[] }>();
  for (const m of models) {
    const f = modelFamily(m);
    const g = groups.get(f.key) ?? { ...f, models: [] };
    g.models.push(m);
    groups.set(f.key, g);
  }
  const order = [...familyKeys(), OTHER.key];
  return order.flatMap((k) => {
    const g = groups.get(k);
    if (!g) return [];
    g.models.sort(byVersionDesc);
    return [g];
  });
}

/** Models from `all` enabled by `selection`, preserving `all`'s order. */
export function resolvedEnabledSet(all: readonly string[], selection: ModelSelection): Set<string> {
  if (selection.mode === "all") return new Set(all);
  if (selection.mode === "none") return new Set();
  const allowed = new Set(all);
  return new Set(selection.models.filter((m) => allowed.has(m)));
}

/** Enable every model (`All`). */
export function selectAll(): ModelSelection {
  return { mode: "all" };
}

/** Disable every model (`None`). */
export function selectNone(): ModelSelection {
  return { mode: "none" };
}

/** Enable only `targets` (within `all`, preserving `all`'s order); returns `None` when none match. */
export function selectOnly(all: readonly string[], targets: readonly string[]): ModelSelection {
  const targetSet = new Set(targets);
  const next = all.filter((m) => targetSet.has(m));
  if (next.length === 0) return selectNone();
  if (next.length === all.length) return selectAll();
  return { mode: "selected", models: next };
}

/**
 * Toggle `targets` on or off within `all`, starting from `currentSelection`.
 * Removing the last enabled model cleanly returns `{ mode: "none" }`.
 */
export function toggleModels(
  all: readonly string[],
  currentSelection: ModelSelection,
  targets: readonly string[],
  enable: boolean,
): ModelSelection {
  const on = resolvedEnabledSet(all, currentSelection);
  const targetSet = new Set(targets);
  const next = all.filter((m) => (enable ? on.has(m) || targetSet.has(m) : on.has(m) && !targetSet.has(m)));
  if (next.length === 0) return selectNone();
  if (next.length === all.length) return selectAll();
  return { mode: "selected", models: next };
}

/** A chat's title from its first message: the first line, at most `max` characters. */
export function chatTitle(text: string, max = 24): string {
  const line = text.trim().split(/\r?\n/)[0].trim();
  return line.length > max ? `${line.slice(0, max - 1)}…` : line;
}

/** Reasoning levels under the names the models themselves use; any other level shows as itself. */
const EFFORT_LABELS: Record<string, string> = { none: "None", minimal: "Minimal", low: "Low", medium: "Medium", high: "High", xhigh: "Extra High", max: "Max", ultra: "Ultra" };

/** What "the model's own level" is called wherever a level is picked. */
export const DEFAULT_EFFORT_LABEL = "Default";

/** "high" → "High", "xhigh" → "Extra High"; a level no CLI here uses yet keeps its own name. */
export function effortLabel(value: string): string {
  return EFFORT_LABELS[value] ?? value;
}

/**
 * A plugin's reasoning effort levels (`PluginInfo.efforts`, lowest first) with their names;
 * empty when it has none. The plugin declares them, so a new vendor needs no change here.
 */
export function effortLevels(efforts: readonly string[] | undefined): { value: string; label: string }[] {
  return (efforts ?? []).map((value) => ({ value, label: effortLabel(value) }));
}

/** The effort an agent's config asks for, if any. */
export function effortOf(config: unknown): string | undefined {
  const e = config && typeof config === "object" ? (config as Record<string, unknown>).effort : undefined;
  return typeof e === "string" && e ? e : undefined;
}

/** The speed an agent's config asks for (a tier id such as "priority"), if any. */
export function speedOf(config: unknown): string | undefined {
  const v = config && typeof config === "object" ? (config as Record<string, unknown>).speed : undefined;
  return typeof v === "string" && v ? v : undefined;
}

/** The speed tiers `model` offers besides Standard (`PluginInfo.speeds_by_model`); none for most. */
export function speedsOf(plugin: { speeds_by_model?: Record<string, ModelSpeed[]> } | undefined, model: string | null | undefined): ModelSpeed[] {
  return plugin?.speeds_by_model?.[model ?? ""] ?? [];
}

/** A tier's name as the CLI gives it ("Fast"); a tier it no longer lists keeps its id. */
export function speedLabel(speeds: readonly ModelSpeed[], id: string): string {
  return speeds.find((s) => s.id === id)?.name ?? id;
}

/** The speed to keep when the model changes: `speed` if the model offers it, else Standard (""). */
export function speedKept(speeds: readonly ModelSpeed[], speed: string | undefined): string {
  return speed && speeds.some((s) => s.id === speed) ? speed : "";
}
