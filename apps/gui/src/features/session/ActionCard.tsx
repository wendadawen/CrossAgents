import { firstSentence } from "../../lib/text";
import { toolError } from "../../lib/toolcall";
import type { ActionTool } from "../../lib/workGroups";
import { Icon, OneLine } from "../../ui";
import { actionCardModel } from "./processModel";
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
  const lazy = useLazyToolDetail(call);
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
  const reason = toolError(resolved);
  return (
    <>
      {reason && <div className={rw.actionReason}>{reason}</div>}
      {!reason && resolved.detail?.error && <pre className="out">{resolved.detail.error}</pre>}
      {resolved.detail?.result && resolved.detail.result !== reason && <pre className="out">{resolved.detail.result}</pre>}
      {resolved.output && <pre className="out">{resolved.output}</pre>}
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
  const { presentation } = model;
  const summary = [
    presentation.state !== "succeeded" && presentation.label,
    model.what,
    firstSentence(model.reason),
    action !== "agent_spawn" && model.answered && firstSentence(model.answered),
  ].filter(Boolean).join("：");
  return (
    <OneLine
      className="action-line"
      tone={presentation.tone}
      icon={presentation.tone === "running" ? <span className="dot accent pulse" /> : presentation.tone === "warn" ? <span>{presentation.state === "unknown" ? "?" : "–"}</span> : <Icon name={presentation.tone === "danger" ? "close" : "check"} size={13} />}
      title={ACTION_LABEL[action]}
      summary={summary}
    >
      {model.hasDetail ? <ActionCardDetail call={call} /> : undefined}
    </OneLine>
  );
}
