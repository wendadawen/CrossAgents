import type { ReactNode } from "react";
import type { Agent } from "@bindings/Agent";
import type { PlannedTask } from "@bindings/PlannedTask";
import type { PluginInfo } from "@bindings/PluginInfo";
import { t } from "../lib/i18n";
import { vendorLabel } from "../lib/models";
import { permissionOf, type CursorMcpStatus } from "../lib/permission";
import { cursorMcpWarning } from "../lib/permissionCapabilities";
import { displayName } from "../lib/text";
import { useModelChoices } from "./ModelChoices";
import { ReasoningPicks } from "./ReasoningPicks";
import { VendorMark } from ".";
import { DetailDisclosure } from "./DetailDisclosure";
import { errorPresentation } from "../lib/errors";
import { Avatar } from "./Avatar";
import { ChipMenu, type MenuItem } from "./Menu";
import rw from "./RunWidgets.module.css";

import type { ReasoningChoice, TaskApprovalRowProps, TeammateOption } from "../lib/usePlanApproval";
export type { ReasoningChoice, TeammateOption };

function mcpStatus(agent?: Agent & { cursor_mcp?: CursorMcpStatus }): CursorMcpStatus | undefined {
  return agent?.cursor_mcp;
}

function mcpMark(warning?: string) {
  return warning ? <DetailDisclosure mode="sheet" triggerClassName="chip small warn" summary="MCP 受限" label="MCP 受限" detail={warning} /> : null;
}

const unguardedMark = (
  <span className="chip small warn" title="本次执行不经确认：危险操作将直接执行">
    不经确认
  </span>
);

export function renderTaskApprovalRow(props: TaskApprovalRowProps): ReactNode {
  const { task, who, plugin, setting, busy, refusal, title, options, onReasoningChange } = props;
  const label = who ? displayName(who) : t("plan.defaultTeammate");
  const icon = who ? <Avatar agent={who} size={16} /> : undefined;
  const items: MenuItem[] = options.map((opt) => ({
    kind: "item",
    key: opt.key,
    label: (
      <span>
        {displayName(opt.agent)}
        {opt.unguarded && <> {unguardedMark}</>}
        {cursorMcpWarning(mcpStatus(opt.agent), permissionOf(opt.agent), task.fresh) && <span className="chip small warn">MCP 受限</span>}
      </span>
    ),
    metadata: { text: opt.metadata, direction: "ltr" },
    tip: cursorMcpWarning(mcpStatus(opt.agent), permissionOf(opt.agent), task.fresh),
    disabledReason: opt.why,
    icon: <Avatar agent={opt.agent} size={18} />,
    on: opt.on,
    disabled: !!opt.why,
    onPick: opt.onPick,
  }));
  return (
    <TaskApprovalRow
      task={task}
      who={who}
      plugin={plugin}
      setting={setting}
      busy={busy}
      refusal={refusal}
      label={label}
      icon={icon}
      title={title}
      items={items}
      unguarded={options.some((option) => option.on && option.unguarded)}
      onReasoningChange={onReasoningChange}
    />
  );
}

export function TaskApprovalRow({
  task,
  who,
  plugin,
  setting,
  busy,
  refusal,
  label,
  icon,
  title,
  items,
  unguarded,
  onReasoningChange,
}: {
  task: PlannedTask;
  who?: Agent;
  plugin?: PluginInfo;
  setting: ReasoningChoice;
  busy: boolean;
  refusal?: string;
  label: string;
  icon?: ReactNode;
  title: string;
  items: MenuItem[];
  unguarded: boolean;
  onReasoningChange: (choice: ReasoningChoice) => void;
}) {
  if (busy) {
    return (
      <span className={rw.whoPick}>
        <button type="button" className="chip-pick" disabled>
          {icon}
          <span className="chip-label">{label}</span>
        </button>
      </span>
    );
  }
  return (
    <span className={rw.whoPick} data-task={task.key}>
      <ChipMenu icon={icon} label={label} title={title} items={items} align="right" searchable={items.length > 6} menuClassName="who-pick-menu" />
      {/* A new segment can run on another model or effort, for this task only. */}
      {task.fresh && plugin ? (
        <TaskModelPicks plugin={plugin} value={setting} onChange={onReasoningChange} />
      ) : (
        <span className="small muted" title={t("plan.keepConversationTip")}>
          {t("plan.keepConversation")}
        </span>
      )}
      {unguarded && unguardedMark}
      {mcpMark(cursorMcpWarning(mcpStatus(who), who && permissionOf(who), task.fresh))}
      {refusal && (
        <span className={rw.planRefused} role="alert">
          <DetailDisclosure mode="sheet" triggerClassName="chip small danger" summary="Hub 拒绝"
            label={errorPresentation(refusal).summary} detail={refusal} />
        </span>
      )}
    </span>
  );
}

/**
 * The model and effort a task's segment runs on: the teammate's own vendor's models (another
 * vendor would be another teammate), then its reasoning levels.
 */
function TaskModelPicks({ plugin, value, onChange }: { plugin: PluginInfo; value: ReasoningChoice; onChange: (choice: ReasoningChoice) => void }) {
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
