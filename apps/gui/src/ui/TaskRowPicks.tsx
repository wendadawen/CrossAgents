import type { ReactNode } from "react";
import type { Agent } from "@bindings/Agent";
import type { PlannedTask } from "@bindings/PlannedTask";
import type { PluginInfo } from "@bindings/PluginInfo";
import { t } from "../lib/i18n";
import { vendorLabel } from "../lib/models";
import { cursorMcpWarning, permissionOf, type CursorMcpStatus, type PermissionChoice } from "../lib/permission";
import { displayName } from "../lib/text";
import { useModelChoices } from "./ModelChoices";
import { PermissionPicks } from "./PermissionPicks";
import { ReasoningPicks } from "./ReasoningPicks";
import { VendorMark } from ".";
import { Avatar } from "./Avatar";
import { ChipMenu, type MenuItem } from "./Menu";
import rw from "./RunWidgets.module.css";

import type { ReasoningChoice, TaskApprovalRowProps, TeammateOption } from "../lib/usePlanApproval";
export type { ReasoningChoice, TeammateOption };

function mcpStatus(agent?: Agent & { cursor_mcp?: CursorMcpStatus }): CursorMcpStatus | undefined {
  return agent?.cursor_mcp;
}

function mcpMark(warning?: string) {
  return warning ? <span className="chip small warn" title={warning}>MCP 受限</span> : null;
}

const unguardedMark = (
  <span className="chip small warn" title="本次执行不经确认：危险操作将直接执行">
    不经确认
  </span>
);

export function renderTaskApprovalRow(props: TaskApprovalRowProps): ReactNode {
  const { task, who, plugin, setting, perm, guardRun, busy, refusal, title, options, onReasoningChange, onPermChange } = props;
  const label = who ? displayName(who) : t("plan.defaultTeammate");
  const icon = who ? <Avatar agent={who} size={16} /> : undefined;
  const items: MenuItem[] = options.map((opt) => ({
    kind: "item",
    key: opt.key,
    label: (
      <span title={opt.why}>
        {displayName(opt.agent)}
        {opt.unguarded && <> {unguardedMark}</>}
        {mcpMark(cursorMcpWarning(mcpStatus(opt.agent), permissionOf(opt.agent), task.fresh))}
      </span>
    ),
    // Greyed out and unselectable, with the reason where the model and state would be.
    sub: opt.why ? <span title={opt.why}>{opt.why}</span> : opt.sub,
    subDir: "ltr",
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
      perm={perm}
      guardRun={guardRun}
      busy={busy}
      refusal={refusal}
      label={label}
      icon={icon}
      title={title}
      items={items}
      onReasoningChange={onReasoningChange}
      onPermChange={onPermChange}
    />
  );
}

export function TaskApprovalRow({
  task,
  who,
  plugin,
  setting,
  perm,
  guardRun,
  busy,
  refusal,
  label,
  icon,
  title,
  items,
  onReasoningChange,
  onPermChange,
}: {
  task: PlannedTask;
  who?: Agent;
  plugin?: PluginInfo;
  setting: ReasoningChoice;
  perm: PermissionChoice;
  guardRun: boolean;
  busy: boolean;
  refusal?: string;
  label: string;
  icon?: ReactNode;
  title: string;
  items: MenuItem[];
  onReasoningChange: (choice: ReasoningChoice) => void;
  onPermChange: (choice: PermissionChoice) => void;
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
      {/* 危险操作怎么处理, for this task's teammate; a guard run with bypass says so here. */}
      <PermissionPicks
        variant="compact"
        label="这个队员的权限"
        value={perm}
        onChange={onPermChange}
        plugin={who?.plugin}
        cursorNative={mcpStatus(who) !== undefined || (who?.driver ?? plugin?.driver) === "cursor-native"}
        cursorWarning={cursorMcpWarning(mcpStatus(who), perm, task.fresh)}
        disabled={busy}
      />
      {guardRun && perm === "bypass" && unguardedMark}
      {refusal && (
        <span className={rw.planRefused} title={refusal} role="alert">
          <span className="chip small danger">hub 拒绝</span>
          <span className={rw.planRefusedText}>{refusal}</span>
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
