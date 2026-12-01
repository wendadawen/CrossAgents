import { useContext, useEffect, useMemo, useState } from "react";
import { ChevronRight, Image as ImageIcon } from "lucide-react";
import { AgentImageContext, Icon, OneLine, firstLine, firstSentence, loadAgentImage, type ImageLoad } from "../../components";
import { ChangeStat, DiffView } from "../../diffview";
import { writeClipboard } from "../../lib/clipboard";
import { parseDiff, tailLines, type DiffFile } from "../../lib/diff";
import { toolChanges, toolError, toolFailed, toolShowsStat } from "../../lib/toolcall";
import { extractToolImagePaths, extractToolImages } from "../../lib/toolimages";
import { duration, failed, stepLine, type ActionTool, type Step } from "../../lib/workGroups";
import { StepProducts } from "../../stepproducts";
import { ToolImages } from "../../toolimages";
import { actionCardModel, needsToolDetail, summarizeProcessSteps } from "./model";
import { useLazyToolDetail } from "./sessionContext";
import type { ToolCall } from "./types";
import styles from "./Session.module.css";

const LIVE_LINES = 4;
const OPEN_LINES = 400;
const took = (ms: number) => (ms < 1000 ? `${ms}ms` : duration(ms));

const ACTION_LABEL: Record<ActionTool, string> = {
  agent_spawn: "加进团队",
  agent_retire: "移出团队",
  agent_set_model: "换模型",
  task_accept: "合并任务",
  task_drop: "丢弃任务",
  run_land: "落地这一轮",
  run_finish: "结束这一轮",
  plan_submit: "提交计划",
};

function ActionCardDetail({ call }: { call: ToolCall }) {
  const agent = useContext(AgentImageContext);
  const useDetail = useLazyToolDetail();
  const lazy = useDetail(agent, call, true);
  if (lazy.loading) return <div className="muted tiny">加载详情…</div>;
  if (lazy.error) {
    return (
      <div>
        <div className="item-error">{lazy.error}</div>
        <button type="button" className="ghost tiny" onClick={lazy.retry}>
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
      {refused && reason && <div className="action-reason">{reason}</div>}
      {resolved.detail?.arguments && (
        <>
          <div className="muted tiny">参数</div>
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

/** A run of tool calls, commands, file reads and reasoning: folded to one 「过程」 entry. */
export function Steps({
  steps,
  cwd,
  live,
}: {
  steps: Step[];
  cwd?: string;
  live?: (id: string | null) => void;
}) {
  const [open, setOpen] = useState(false);
  const newest = steps[steps.length - 1];
  const shown = open && newest?.type === "tool_call" ? newest.tool_call_id : null;
  useEffect(() => {
    live?.(shown);
  }, [live, shown]);
  const bad = steps.some(failed);
  const summary = useMemo(() => summarizeProcessSteps(steps), [steps]);
  return (
    <div className={`steps ca-proc ${styles.proc}`}>
      <button
        type="button"
        className={`ca-proc-toggle ${styles.procToggle} ${bad ? `bad ${styles.procToggleBad}` : ""}`}
        onClick={() => setOpen(!open)}
        aria-expanded={open}
        title={bad ? `${summary}（有一步没有成功，展开看原因）` : summary}
      >
        <ChevronRight size={14} strokeWidth={1.75} absoluteStrokeWidth aria-hidden="true" className={`ca-proc-chev ${styles.procChev}`} />
        <span className={styles.procSummary}>{summary}</span>
      </button>
      {open && (
        <div className={`ca-proc-list ${styles.procList}`}>
          {steps.map((s, i) => (
            <StepRow key={i} step={s} cwd={cwd} />
          ))}
          <StepProducts steps={steps} />
        </div>
      )}
    </div>
  );
}

export function StepRow({ step, cwd }: { step: Step; cwd?: string }) {
  if (step.type === "output") {
    return (
      <details className="thought">
        <summary>推理</summary>
        <div className="body">{step.text}</div>
      </details>
    );
  }
  if (step.type === "permission") {
    const allowed = step.decision === "allow" || step.decision === "allow_for_session";
    return (
      <div className="tool" title={`${step.kind} · ${step.decision}`}>
        <span className={allowed ? "pass" : "fail"}>{allowed ? "✓" : "✕"}</span>
        <span className="title muted">
          {allowed ? "已授权" : "已拒绝"}：{step.title}
        </span>
      </div>
    );
  }
  return <ToolStep step={step} cwd={cwd} />;
}

/** One tool call; a click opens what it did (output, exit code, diffs, arguments). */
export function ToolStep({ step, cwd }: { step: ToolCall; cwd?: string }) {
  const [open, setOpen] = useState(false);
  const d = step.detail;
  const running = step.status === "in_progress" || step.status === "pending";
  const bad = toolFailed(step);
  const code = d?.exit_code;
  const changes = toolChanges(step).flatMap((c) => parseDiff(c.diff, c.path));
  const hasImages =
    (!!d?.result && extractToolImages(d.result).images.length > 0) ||
    (!!d?.arguments && extractToolImagePaths(d.arguments).length > 0);
  const more = !!(d || step.output || needsToolDetail(step));
  if (bad) {
    const reason = firstLine(hasImages ? extractToolImages(toolError(step) ?? "").text : toolError(step));
    return (
      <div className="tool-step failed">
        <OneLine
          tone="danger"
          icon={
            <>
              <Icon name="close" size={13} />
              {hasImages && (
                <span className="tool-image-indicator" aria-label="含图片">
                  <ImageIcon size={14} />
                </span>
              )}
            </>
          }
          title={stepLine(step, cwd)}
          summary={[code != null && code !== 0 ? `退出 ${code}` : "", reason || "失败"].filter(Boolean).join("，")}
        >
          {more ? <ToolDetailView step={step} changes={changes} /> : undefined}
        </OneLine>
      </div>
    );
  }
  const tone = running ? "accent pulse" : "ok";
  const live = running && step.output ? tailLines(step.output, LIVE_LINES) : undefined;
  return (
    <div className="tool-step">
      <button
        className="tool"
        onClick={() => more && setOpen(!open)}
        aria-expanded={more ? open : undefined}
        disabled={!more}
        title={step.title}
      >
        <span className={`dot ${tone}`} />
        <span className="title">{stepLine(step, cwd)}</span>
        {hasImages && (
          <span className="tool-image-indicator" aria-label="含图片">
            <ImageIcon size={14} />
          </span>
        )}
        {code != null && code !== 0 ? <span className="chip danger tiny">退出 {code}</span> : null}
        {d?.duration_ms != null && <span className="muted tiny">{took(d.duration_ms)}</span>}
        {toolShowsStat(step) && changes.length > 0 && <ChangeStat files={changes} />}
        {more && (
          <span className="disclosure muted" aria-hidden="true">
            {open ? "▾" : "▸"}
          </span>
        )}
      </button>
      {live && !open && <pre className="out live">{live.text}</pre>}
      {open && <ToolDetailView step={step} changes={changes} />}
    </div>
  );
}

/** Lazy-loaded detail view for a tool step (supports `slim=true` transcript loading). */
export function ToolDetailView({ step, changes }: { step: ToolCall; changes: DiffFile[] }) {
  const agent = useContext(AgentImageContext);
  const useDetail = useLazyToolDetail();
  const lazy = useDetail(agent, step, true);
  const resolvedStep = lazy.step;
  const d = resolvedStep.detail;
  const resolvedChanges = useMemo(
    () => (changes.length > 0 ? changes : toolChanges(resolvedStep).flatMap((c) => parseDiff(c.diff, c.path))),
    [changes, resolvedStep],
  );
  const paths = useMemo(() => extractToolImagePaths(d?.arguments ?? ""), [d?.arguments]);
  const [loaded, setLoaded] = useState<Record<string, ImageLoad>>({});
  useEffect(() => {
    if (!agent) return;
    let active = true;
    setLoaded({});
    for (const path of paths) {
      void loadAgentImage(agent, path).then((value) => {
        if (active) setLoaded((old) => ({ ...old, [path]: value }));
      });
    }
    return () => {
      active = false;
    };
  }, [agent, paths]);

  if (lazy.loading) {
    return (
      <div className="tool-detail">
        <div className="muted tiny">加载详情…</div>
      </div>
    );
  }
  if (lazy.error) {
    return (
      <div className="tool-detail">
        <div className="item-error">{lazy.error}</div>
        <button type="button" className="ghost tiny" onClick={lazy.retry}>
          重试
        </button>
      </div>
    );
  }
  const output = d?.output ?? resolvedStep.output;
  const shown = output != null ? tailLines(output, OPEN_LINES) : undefined;
  const rawError = toolFailed(resolvedStep) ? toolError(resolvedStep) : undefined;
  const error = rawError ? extractToolImages(rawError).text : undefined;
  const extracted = d?.result != null ? extractToolImages(d.result) : undefined;
  const resultImages = (extracted?.images ?? []).map((src, i) => ({
    src,
    alt: `${resolvedStep.title} 图片 ${i + 1}`,
    caption: paths.filter((path) => loaded[path]?.src === src).join("、") || undefined,
  }));
  const pathImages = paths.flatMap((path) =>
    loaded[path]?.src && !extracted?.images.includes(loaded[path].src!)
      ? [{ src: loaded[path].src!, alt: `${resolvedStep.title} 图片`, caption: path }]
      : [],
  );
  const result = extracted?.text ? tailLines(extracted.text, OPEN_LINES).text : undefined;
  return (
    <div className="tool-detail">
      {d?.command && <pre className="cmd">$ {d.command}</pre>}
      {d?.cwd && <div className="muted tiny mono">{d.cwd}</div>}
      {error && <div className="item-error">{error}</div>}
      {shown && (
        <>
          {shown.hidden > 0 && <div className="muted tiny">… 前面还有 {shown.hidden} 行</div>}
          <pre className="out">{shown.text || "（没有输出）"}</pre>
        </>
      )}
      {d?.exit_code != null && (
        <div className={`tiny ${d.exit_code === 0 ? "muted" : "fail"}`}>
          退出码 {d.exit_code}
          {d.duration_ms != null ? ` · ${took(d.duration_ms)}` : ""}
        </div>
      )}
      {resolvedChanges.length > 0 && <DiffView files={resolvedChanges} />}
      {d?.arguments && (
        <>
          <div className="muted tiny">参数</div>
          <pre className="out">{d.arguments}</pre>
          <ToolImages images={pathImages} />
          {paths.map((path) =>
            loaded[path]?.error ? (
              <div className="tool-image-error" key={path}>
                {path}：{loaded[path].error}
              </div>
            ) : !loaded[path] ? (
              <div className="tool-image-loading" key={path}>
                {path}：加载中…
              </div>
            ) : null,
          )}
        </>
      )}
      {d?.result != null && (
        <>
          <div className="tool-result-heading">
            <span className="muted tiny">结果</span>
            <button className="ghost tiny" onClick={() => void writeClipboard(d.result!)}>
              复制原始结果
            </button>
          </div>
          <ToolImages images={resultImages} />
          {result && result !== error && <pre className="out">{result}</pre>}
        </>
      )}
    </div>
  );
}
