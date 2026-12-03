import { useContext, useEffect, useMemo, useState } from "react";
import { DiffView } from "../../ui/DiffView";
import { writeClipboard } from "../../lib/clipboard";
import { parseDiff, tailLines, type DiffFile } from "../../lib/diff";
import { toolChanges, toolError, toolFailed } from "../../lib/toolcall";
import { extractToolImagePaths, extractToolImages } from "../../lib/toolimages";
import { duration } from "../../lib/workLive";
import { AgentImageContext, useProseRuntime, type ImageLoad } from "../../ui/Prose";
import { ToolImages } from "./ToolImages";
import { useLazyToolDetail } from "./sessionContext";
import type { ToolCall } from "./types";
import rw from "../../ui/RunWidgets.module.css";

export const formatStepDuration = (ms: number) => (ms < 1000 ? `${ms}ms` : duration(ms));

const OPEN_LINES = 400;
const took = (ms: number) => (ms < 1000 ? `${ms}ms` : duration(ms));

/** Lazy-loaded detail view for a tool step (supports `slim=true` transcript loading). */
export function ToolDetailView({ step, changes }: { step: ToolCall; changes: DiffFile[] }) {
  const agent = useContext(AgentImageContext);
  const { loadImage } = useProseRuntime();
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
    if (!agent || !loadImage) return;
    let active = true;
    setLoaded({});
    for (const path of paths) {
      void loadImage(agent, path).then((value) => {
        if (active) setLoaded((old) => ({ ...old, [path]: value }));
      });
    }
    return () => {
      active = false;
    };
  }, [agent, loadImage, paths]);

  if (lazy.loading) {
    return (
      <div className={rw.toolDetail}>
        <div className={`muted ${rw.tiny}`}>加载详情…</div>
      </div>
    );
  }
  if (lazy.error) {
    return (
      <div className={rw.toolDetail}>
        <div className="item-error">{lazy.error}</div>
        <button type="button" className={`ghost ${rw.tiny}`} onClick={lazy.retry}>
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
    <div className={rw.toolDetail}>
      {d?.command && <pre className="cmd">$ {d.command}</pre>}
      {d?.cwd && <div className={`muted ${rw.tiny} mono`}>{d.cwd}</div>}
      {error && <div className="item-error">{error}</div>}
      {shown && (
        <>
          {shown.hidden > 0 && <div className={`muted ${rw.tiny}`}>… 前面还有 {shown.hidden} 行</div>}
          <pre className="out">{shown.text || "（没有输出）"}</pre>
        </>
      )}
      {d?.exit_code != null && (
        <div className={`${rw.tiny} ${d.exit_code === 0 ? "muted" : rw.fail}`}>
          退出码 {d.exit_code}
          {d.duration_ms != null ? ` · ${took(d.duration_ms)}` : ""}
        </div>
      )}
      {resolvedChanges.length > 0 && <DiffView files={resolvedChanges} />}
      {d?.arguments && (
        <>
          <div className={`muted ${rw.tiny}`}>参数</div>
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
            <span className={`muted ${rw.tiny}`}>结果</span>
            <button className={`ghost ${rw.tiny}`} onClick={() => void writeClipboard(d.result!)}>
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
