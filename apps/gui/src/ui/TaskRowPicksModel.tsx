import type { PluginInfo } from "@bindings/PluginInfo";
import { vendorLabel } from "../lib/models";
import type { ReasoningChoice } from "../lib/usePlanApproval";
import { VendorMark } from "./Marks";
import { useModelChoices } from "./ModelChoices";
import { ReasoningPicks } from "./ReasoningPicks";
import { ChipMenu } from "./Menu";

/**
 * The model and effort a task's segment runs on: the teammate's own vendor's models (another
 * vendor would be another teammate), then its reasoning levels.
 */
export function TaskModelPicks({ plugin, value, onChange }: { plugin: PluginInfo; value: ReasoningChoice; onChange: (choice: ReasoningChoice) => void }) {
  const { modelMenu, chipLabel, choiceLabel } = useModelChoices([plugin]);
  const current = { plugin: plugin.name, model: value.model ?? "" };
  return (
    <>
      <ChipMenu
        className="chip-model"
        icon={<VendorMark plugin={plugin.name} size={14} />}
        label={value.model ? chipLabel(current) : vendorLabel(plugin.name)}
        title={value.model ? `这个任务用 ${choiceLabel(current)}` : "这个任务用的模型"}
        items={modelMenu(
          (c) => c.model === value.model,
          (c) => onChange({ model: c.model, effort: value.effort }),
        )}
        searchable
      />
      <ReasoningPicks plugin={plugin} model={value.model} effort={value.effort} onChange={(model, effort) => onChange({ model, effort })} />
    </>
  );
}
