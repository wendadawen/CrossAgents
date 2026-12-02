import type { PluginInfo } from "@bindings/PluginInfo";
import { Icon } from "../../ui";
import { ChipMenu, type MenuItem } from "../../ui/Menu";
import { vendorLabel } from "../../lib/models";
import { DEFAULT_EFFORT_LABEL } from "../../lib/modelSelection";
import { t } from "../../lib/i18n";
import { cursorModeLabel, cursorVariantsOrdered, reasoningChoices, reasoningText, usesVariantReasoning } from "../../lib/reasoning";

/**
 * Native effort is config; Cursor / Antigravity modes are real model IDs from the offered catalog.
 * A place that keeps a speed tier too (`onSpeed`: a teammate's row) gets the Speed rows under the
 * Effort ones, for a model that offers any.
 */
export function ReasoningPicks({ plugin, model, effort = "", speed = "", variantsOnly = false, className = "chip-reasoning", onChange, onSpeed }: {
  plugin?: PluginInfo; model: string | null; effort?: string; speed?: string; variantsOnly?: boolean; className?: string;
  onChange: (model: string | null, effort: string) => void;
  onSpeed?: (speed: string) => void;
}) {
  if (!plugin) return null;
  if (usesVariantReasoning(plugin.name)) {
    if (model) {
      // Only IDs the CLI offered: each menu item is a real variant of this base model.
      const variants = cursorVariantsOrdered(plugin.models, model);
      if (variants.length > 1) {
        const items = variants.map((v): MenuItem => ({ kind: "item", key: v, label: cursorModeLabel(v), sub: v, on: v === model, onPick: () => onChange(v, "") }));
        return <ChipMenu className={className} icon={<Icon name="brain" size={13} />} title={`${vendorLabel(plugin.name)} 推理 · 仅列出 CLI 提供的模型变体`} label={cursorModeLabel(model)} items={items} up />;
      }
    }
    if (variantsOnly || plugin.name === "cursor") return null;
  }
  if (variantsOnly) return null;
  const choices = reasoningChoices(plugin, model);
  const speeds = onSpeed ? choices.speeds : [];
  if (!choices.levels.length && !speeds.length) return null;
  const effortItems: MenuItem[] = choices.levels.length
    ? [{ kind: "item", key: "", label: DEFAULT_EFFORT_LABEL, on: !effort, onPick: () => onChange(model, "") },
      ...choices.levels.map((l): MenuItem => ({ kind: "item", key: l.value, label: l.label, on: effort === l.value, onPick: () => onChange(model, l.value) }))]
    : [];
  const speedItems: MenuItem[] = speeds.length
    ? [{ kind: "item", key: "speed:", label: t("home.speedStandard"), on: !speed, onPick: () => onSpeed?.("") },
      ...speeds.map((s): MenuItem => ({ kind: "item", key: `speed:${s.id}`, label: s.name, on: speed === s.id, onPick: () => onSpeed?.(s.id) }))]
    : [];
  // Two groups need their names; one speaks for itself.
  const groups = effortItems.length && speedItems.length;
  const items: MenuItem[] = [
    ...(groups ? [{ kind: "header", key: "h-effort", label: t("home.effort") } satisfies MenuItem] : []),
    ...effortItems,
    ...(groups ? [{ kind: "header", key: "h-speed", label: t("home.speed") } satisfies MenuItem] : []),
    ...speedItems,
  ];
  const label = reasoningText(choices, { model, effort, speed: onSpeed ? speed : "" }) || (speedItems.length && !effortItems.length ? t("home.speedStandard") : DEFAULT_EFFORT_LABEL);
  return <ChipMenu className={className} icon={<Icon name="brain" size={13} />} title="推理强度" label={label} items={items} up />;
}
