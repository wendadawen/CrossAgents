import { useContext } from "react";
import { firstSentence } from "../../lib/text";
import { toolError, toolFailed } from "../../lib/toolcall";
import type { ActionTool } from "../../lib/workGroups";
import { AgentImageContext } from "../../ui/Prose";
import { Icon, OneLine } from "../../ui";
import { actionCardModel } from "./model";
import { useLazyToolDetail } from "./sessionContext";
import type { ToolCall } from "./types";
import rw from "../../ui/RunWidgets.module.css";

const ACTION_LABEL: Record<ActionTool, string> = {
  agent_spawn: "加进团队",
  agent_retire: "移出团队",
  agent_set_model: "换模型",
  task_accept: "合并任务",
  task_drop: "丢弃任务",
  run_land: "合并结果",
  run_finish: "结束任务",
  plan_submit: "提交计划",
};

function ActionCardDetail({ call }: { call: ToolCall }) {
  const agent = useContext(AgentImageContext);
  const useDetail = useLazyToolDetail();
  const lazy = useDetail(agent, call, true);
  if (lazy.loading) return <div className={`muted ${rw.tiny}`}>加载详情…</div>;
  if (lazy.error) {
    return (
      <div>
        <div className="item-error">{lazy.error}</div>
        <button type="button" className={`ghost ${rw.tiny}`} onClick={lazy.retry}>
          重试
        </button>
      </div>
    );
  }
  const resolved = lazy.step;
  const raw = toolError(resolved);
  const refused = toolFailed(resolved) || /^(conflict|not found|invalid|unsupported)|not recruited/i.test(raw ?? "");
  const reason = raw?.replace(/^(conflict|not found|invalid|unsupported)\s*:\s*/i, "");
  return (
    <>
      {refused && reason && <div className={rw.actionReason}>{reason}</div>}
      {resolved.detail?.arguments && (
        <>
          <div className={`muted ${rw.tiny}`}>参数</div>
          <pre className="out">{resolved.detail.arguments}</pre>
        </>
      )}
    </>
  );
}

/** A call that changed (or tried to change) the team or the code, rendered as one line. */
export function ActionCard({ action, call }: { action: ActionTool; call: ToolCall }) {
  const model = actionCardModel(action, call);
  const summary = (
    model.running
      ? ["进行中", model.what]
      : model.refused
        ? [model.what, firstSentence(model.reason)]
        : [model.what, action !== "agent_spawn" && model.answered && firstSentence(model.answered)]
  )
    .filter(Boolean)
    .join("：");
  return (
    <OneLine
      className="action-line"
      tone={model.running ? "running" : model.refused ? "danger" : "ok"}
      icon={model.running ? <span className="dot accent pulse" /> : <Icon name={model.refused ? "close" : "check"} size={13} />}
      title={ACTION_LABEL[action]}
      summary={summary}
    >
      {model.hasDetail ? <ActionCardDetail call={call} /> : undefined}
    </OneLine>
  );
}
