import { useState } from "react";
import { Image as ImageIcon } from "lucide-react";
import { ChangeStat } from "../../ui/DiffView";
import { parseDiff, tailLines } from "../../lib/diff";
import { firstLine } from "../../lib/text";
import { toolChanges, toolError, toolPresentation, toolShowsStat } from "../../lib/toolcall";
import { toolCallNeedsDetail } from "../../lib/toolcallObservation";
import { extractToolImagePaths, extractToolImages } from "../../lib/toolimages";
import { stepLine } from "../../lib/workGroups";
import { Icon, OneLine } from "../../ui";
import { ToolDetailView, formatStepDuration as took } from "./ToolDetailView";
import type { ToolCall } from "./types";
import rw from "../../ui/RunWidgets.module.css";

const LIVE_LINES = 4;

/** One tool call; a click opens what it did (output, exit code, diffs, arguments). */
export function ToolStep({ step, cwd }: { step: ToolCall; cwd?: string }) {
  const [open, setOpen] = useState(false);
  const d = step.detail;
  const presentation = toolPresentation(step);
  const running = presentation.tone === "running";
  const bad = presentation.tone === "danger" || presentation.tone === "warn";
  const changes = toolChanges(step).flatMap((c) => parseDiff(c.diff, c.path));
  const hasImages =
    (!!d?.result && extractToolImages(d.result).images.length > 0) ||
    (!!d?.arguments && extractToolImagePaths(d.arguments).length > 0);
  const more = !!(d || step.output || toolCallNeedsDetail(step));
  if (bad) {
    const reason = firstLine(hasImages ? extractToolImages(toolError(step) ?? "").text : toolError(step));
    return (
      <div className={`${rw.toolStep} failed`}>
        <OneLine
          tone={presentation.tone}
          icon={
            <>
              {presentation.tone === "danger" ? <Icon name="close" size={13} /> : <span>{presentation.state === "unknown" ? "?" : "–"}</span>}
              {hasImages && (
                <span className="tool-image-indicator" aria-label="含图片">
                  <ImageIcon size={14} />
                </span>
              )}
            </>
          }
          title={stepLine(step, cwd)}
          summary={[presentation.label, presentation.state === "failed" && presentation.exitCode !== undefined ? `退出 ${presentation.exitCode}` : undefined, reason].filter(Boolean).join("，")}
        >
          {more ? <ToolDetailView step={step} changes={changes} /> : undefined}
        </OneLine>
      </div>
    );
  }
  const tone = running ? "accent pulse" : "ok";
  const live = running && step.output ? tailLines(step.output, LIVE_LINES) : undefined;
  return (
    <div className={rw.toolStep}>
      <button
        className={`tool ${rw.toolBtn}`}
        onClick={() => more && setOpen(!open)}
        aria-expanded={more ? open : undefined}
        disabled={!more}
        title={step.title}
      >
        <span className={`dot ${tone}`} />
        <span className="title">{stepLine(step, cwd)}</span>
        {presentation.state === "pending" && <span className={`muted ${rw.tiny}`}>{presentation.label}</span>}
        {hasImages && (
          <span className="tool-image-indicator" aria-label="含图片">
            <ImageIcon size={14} />
          </span>
        )}
        {d?.duration_ms != null && <span className={`muted ${rw.tiny}`}>{took(d.duration_ms)}</span>}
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
