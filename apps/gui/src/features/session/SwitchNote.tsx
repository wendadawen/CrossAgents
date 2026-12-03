import type { TimelineEntry } from "@bindings/TimelineEntry";
import { prettyModel } from "../../lib/models";
import { DEFAULT_EFFORT_LABEL, effortLabel } from "../../lib/modelSelection";
import { clock, full as time } from "../../lib/time";
import { Icon } from "../../ui";
import sl from "./StreamLayout.module.css";

/** "模型 Haiku → Sonnet · 推理 Default → Low": only what changed. */
export function SwitchNote({ change }: { change: Extract<TimelineEntry, { kind: "model_switch" }> }) {
  const model = (m: string | null) => (m ? prettyModel(m) : "默认模型");
  const effort = (e: string | null) => (e ? effortLabel(e) : DEFAULT_EFFORT_LABEL);
  const parts: string[] = [];
  if (change.model !== change.from_model) parts.push(`模型 ${model(change.from_model)} → ${model(change.model)}`);
  if (change.effort !== change.from_effort) parts.push(`推理 ${effort(change.from_effort)} → ${effort(change.effort)}`);
  return (
    <div className={sl.switchNote} title={`${time(change.at)} · 下一条消息会告诉 agent 这次切换`}>
      <Icon name="brain" size={13} />
      <span>{parts.join("，")}</span>
      <span className={sl.switchAt}>{clock(change.at)}</span>
    </div>
  );
}
