import type { ModelSelection } from "@bindings/ModelSelection";
import type { ModelSpeed } from "@bindings/ModelSpeed";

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
