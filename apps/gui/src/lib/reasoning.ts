import type { ModelSpeed } from "@bindings/ModelSpeed";
import type { PluginInfo } from "@bindings/PluginInfo";
import { DEFAULT_EFFORT_LABEL, effortLabel, effortLevels, speedLabel, speedsOf } from "./modelSelection.ts";

/** Vendors whose CLI encodes reasoning modes/effort directly in offered model IDs. */
export function usesVariantReasoning(plugin: string | undefined): boolean {
  return plugin === "cursor" || plugin === "antigravity";
}

/** Cursor and Antigravity encode reasoning modes in model IDs; never manufacture an ID the CLI didn't offer. */
export function cursorMode(model: string) {
  let base = model;
  let fast = false;
  let thinking = false;
  let effort = "";
  let suffix: RegExpMatchArray | null;
  while ((suffix = base.match(/-(extra-high|fast|thinking|minimal|low|medium|high|xhigh|max|none)$/))) {
    const value = suffix[1];
    base = base.slice(0, -suffix[0].length);
    if (value === "fast") fast = true;
    else if (value === "thinking") thinking = true;
    else effort = value === "extra-high" ? "xhigh" : value;
  }
  return { base, fast, thinking, effort };
}

export function cursorVariants(models: readonly string[], model: string) {
  const base = cursorMode(model).base;
  return models.filter((m) => cursorMode(m).base === base);
}

/** One entry per base model in first-seen order, with every offered variant ID of that base. */
export function cursorFamilies(models: readonly string[]): { base: string; variants: string[] }[] {
  const families = new Map<string, string[]>();
  for (const m of models) {
    const base = cursorMode(m).base;
    const list = families.get(base);
    if (list) list.push(m);
    else families.set(base, [m]);
  }
  return [...families].map(([base, variants]) => ({ base, variants }));
}

/** "claude-opus-5-thinking-high-fast" → "High · Thinking · Fast"; a bare base is "Default". */
export function cursorModeLabel(model: string): string {
  const mode = cursorMode(model);
  const parts = [mode.effort ? effortLabel(mode.effort) : "", mode.thinking ? "Thinking" : "", mode.fast ? "Fast" : ""].filter(Boolean);
  return parts.length ? parts.join(" · ") : DEFAULT_EFFORT_LABEL;
}

const EFFORT_ORDER = ["none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra"];

/** A base's offered variants for a menu: no effort suffix first, then weakest to strongest; standard before Thinking; Fast off before on. */
export function cursorVariantsOrdered(models: readonly string[], model: string): string[] {
  const rank = (m: string) => {
    const mode = cursorMode(m);
    const e = mode.effort ? EFFORT_ORDER.indexOf(mode.effort) : -1;
    return [mode.effort && e === -1 ? EFFORT_ORDER.length : e, Number(mode.thinking), Number(mode.fast)];
  };
  return cursorVariants(models, model)
    .map((m, i) => ({ m, i, r: rank(m) }))
    .sort((a, b) => a.r[0] - b.r[0] || a.r[1] - b.r[1] || a.r[2] - b.r[2] || a.i - b.i)
    .map((x) => x.m);
}

/** One entry per base model, preserving the selected variant and the CLI's default order. */
export function reasoningModels(plugin: string, models: readonly string[], selected?: string | null): string[] {
  if (!usesVariantReasoning(plugin)) return [...models];
  const seen = new Set<string>();
  return models.filter((m) => {
    const base = cursorMode(m).base;
    if (seen.has(base)) return false;
    seen.add(base);
    return true;
  }).map((m) => selected && models.includes(selected) && cursorMode(selected).base === cursorMode(m).base ? selected : m);
}

/** Change one dimension while retaining others where possible; every result is offered. */
export function cursorWith(models: readonly string[], model: string, change: Partial<ReturnType<typeof cursorMode>>): string | undefined {
  const wanted = { ...cursorMode(model), ...change };
  const keys = Object.keys(change) as (keyof typeof wanted)[];
  return cursorVariants(models, model).filter((m) => {
    const mode = cursorMode(m);
    if (change.effort !== undefined && (mode.thinking !== wanted.thinking || mode.fast !== wanted.fast)) return false;
    if (change.fast !== undefined && (mode.thinking !== wanted.thinking || mode.effort !== wanted.effort)) return false;
    return keys.every((k) => mode[k] === wanted[k]);
  })
    .sort((a, b) => {
      const score = (m: string) => {
        const mode = cursorMode(m);
        return Number(mode.thinking !== wanted.thinking) * 4 + Number(mode.fast !== wanted.fast) * 2 + Number(mode.effort !== wanted.effort);
      };
      return score(a) - score(b);
    })[0];
}

/** What a model menu can offer for reasoning: the three rows of Cursor's one chip (the model is the list). */
export type ReasoningChoices = {
  /** Cursor / Antigravity encode effort in model IDs: a base's offered IDs, when it has several. */
  variants: string[];
  /** The effort levels the model takes, lowest first (none for a vendor that uses variants). */
  levels: { value: string; label: string }[];
  /** The speed tiers besides Standard (Codex's Fast and Ultrafast). */
  speeds: ModelSpeed[];
};

export function reasoningChoices(plugin: PluginInfo | undefined, model: string | null | undefined): ReasoningChoices {
  const variants = plugin && model && usesVariantReasoning(plugin.name) ? cursorVariantsOrdered(plugin.models, model) : [];
  const byId = usesVariantReasoning(plugin?.name) && (variants.length > 1 || plugin?.name === "cursor");
  return {
    variants: variants.length > 1 ? variants : [],
    levels: byId ? [] : effortLevels(plugin?.efforts_by_model?.[model ?? ""] ?? plugin?.efforts),
    speeds: speedsOf(plugin, model),
  };
}

/** Whether there is any row to show. */
export function hasReasoning(choices: ReasoningChoices): boolean {
  return choices.variants.length > 0 || choices.levels.length > 0 || choices.speeds.length > 0;
}

/** The chosen reasoning as a chip shows it: "High · Fast", "High · Thinking · Fast"; nothing for the defaults. */
export function reasoningText(choices: ReasoningChoices, pick: { model: string | null | undefined; effort?: string; speed?: string }): string {
  const effort = choices.variants.length > 0 && pick.model ? cursorModeLabel(pick.model) : pick.effort ? effortLabel(pick.effort) : "";
  const speed = pick.speed ? speedLabel(choices.speeds, pick.speed) : "";
  return [effort === DEFAULT_EFFORT_LABEL ? "" : effort, speed].filter(Boolean).join(" · ");
}
