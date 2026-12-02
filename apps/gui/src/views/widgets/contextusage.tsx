// The context meter is a button: it opens what the window holds in words, and 压缩上下文 —
// which never depends on a threshold, so the person can always find it. In the header it is a
// ring and 「上下文 38%」, orange from 80%, the tokens on hover. The same popup serves the topbar meter and
// the info rail's 上下文 card; the agent's own status says why it cannot run right now, and a
// failure is the hub's own sentence, not a silent no-op.

import { useCallback, useEffect, useLayoutEffect, useRef, useState, type CSSProperties } from "react";
import { createPortal } from "react-dom";
import type { Agent } from "@bindings/Agent";
import type { TranscriptUsage } from "@bindings/TranscriptUsage";
import { api, errorText } from "../../api";
import { Icon } from "../../ui";
import "./ContextUsage.module.css";
import { displayName } from "../../lib/text";
import { contextMeter, hasContextUsage, NO_WINDOW_NOTE } from "../../features/context/contextView";
import { useBackHandler } from "../../lib/useBackHandler";
import { usePlatform } from "../../platform";
import { AdaptiveSheet } from "../../shell/AdaptiveSheet";
import { getVisualViewportBox, placeFloating, type Placement } from "../../ui/floating";

/** Why 压缩上下文 cannot start now, in the words on screen; undefined when it can. */
export function compactBlocked(agent: Agent): string | undefined {
  if (agent.status === "running") return "回复完才能压缩";
  if (agent.status === "starting") return "正在启动，稍后再压缩";
  return undefined;
}

/** Compacting a conversation: busy while the hub works, and its own words when it refuses. */
export function useCompact(agent: Agent) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const blocked = compactBlocked(agent);

  async function compact() {
    if (blocked || busy) return;
    setBusy(true);
    setError(undefined);
    try {
      await api.compactAgent(agent.id);
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  }

  return { busy, error, blocked, compact };
}

const short = (n: number) => (n >= 1e6 ? `${(n / 1e6).toFixed(1)}M` : n >= 1000 ? `${(n / 1000).toFixed(1)}k` : `${n}`);
const pctOf = (u: TranscriptUsage) => Math.min(100, Math.round((u.used / u.size) * 100));

/**
 * The entry to context usage and compacting: the meter in the topbar (`variant="topbar"`), or
 * the 上下文 card's first row in the rail. With no usage yet it is still an entry — the popup
 * says so and still offers to compact.
 */
export function ContextUsageButton({ agent, usage, variant }: { agent: Agent; usage: TranscriptUsage | null; variant: "topbar" | "rail" }) {
  const { layout } = usePlatform();
  const narrow = layout === "narrow";
  const [open, setOpen] = useState(false);
  const [place, setPlace] = useState<Placement | null>(null);
  const ref = useRef<HTMLDivElement>(null);
  const popRef = useRef<HTMLDivElement>(null);
  const compact = useCompact(agent);
  const has = hasContextUsage(usage);
  const known = has && usage.size > 0;
  const pct = known ? pctOf(usage) : 0;
  const meter = contextMeter(usage);

  const reposition = useCallback(() => {
    const trigger = ref.current?.querySelector("button");
    const pop = popRef.current;
    if (!trigger || !pop) return;
    const r = trigger.getBoundingClientRect();
    const vv = getVisualViewportBox();
    if (r.bottom < vv.offsetTop || r.top > vv.offsetTop + vv.height || r.right < vv.offsetLeft || r.left > vv.offsetLeft + vv.width) {
      setOpen(false);
      return;
    }
    const next = placeFloating(
      { top: r.top, left: r.left, width: r.width, height: r.height },
      { width: pop.offsetWidth, height: pop.scrollHeight },
      vv,
      { align: "end", gap: 6, margin: 8 },
    );
    setPlace((old) =>
      old && old.top === next.top && old.left === next.left && old.maxWidth === next.maxWidth && old.maxHeight === next.maxHeight ? old : next,
    );
  }, []);

  useLayoutEffect(() => {
    if (!open || narrow) {
      setPlace(null);
      return;
    }
    reposition();
  }, [open, narrow, reposition, has, usage?.used, usage?.size, compact.busy, compact.blocked, compact.error]);

  useBackHandler(open && !narrow, () => setOpen(false));

  useEffect(() => {
    if (!open || narrow) return;
    const close = (e: PointerEvent) => {
      const target = e.target as Node;
      if (ref.current?.contains(target) || popRef.current?.contains(target)) return;
      setOpen(false);
    };
    const escape = (e: globalThis.KeyboardEvent) => e.key === "Escape" && setOpen(false);
    const follow = (e: Event) => {
      if (e.target instanceof Node && popRef.current?.contains(e.target)) return;
      reposition();
    };
    const vv = window.visualViewport;
    window.addEventListener("pointerdown", close);
    window.addEventListener("keydown", escape);
    window.addEventListener("resize", follow);
    window.addEventListener("scroll", follow, true);
    vv?.addEventListener("resize", follow);
    vv?.addEventListener("scroll", follow);
    return () => {
      window.removeEventListener("pointerdown", close);
      window.removeEventListener("keydown", escape);
      window.removeEventListener("resize", follow);
      window.removeEventListener("scroll", follow, true);
      vv?.removeEventListener("resize", follow);
      vv?.removeEventListener("scroll", follow);
    };
  }, [open, narrow, reposition]);

  const popStyle: CSSProperties = place
    ? { position: "fixed", top: place.top, left: place.left, bottom: "auto", maxWidth: place.maxWidth, maxHeight: place.maxHeight }
    : { position: "fixed", top: 0, left: 0, bottom: "auto", visibility: "hidden" };

  return (
    // Not the bare variant name as a class: `rail` is the info rail's own class (absolute, top
    // right of the pane), and `topbar` is the pane header itself (48px tall with a bottom border).
    <div className={`ctx-pop ${variant === "rail" ? "ctx-pop-rail" : "ctx-pop-topbar"}`} ref={ref}>
      {variant === "topbar" ? (
        <button
          type="button"
          className={`ca-ctx ${meter?.high ? "high" : ""} ${open ? "open" : ""}`}
          onClick={() => setOpen(!open)}
          aria-haspopup="dialog"
          aria-expanded={open}
          title={meter ? meter.title : "还没有用量"}
          aria-label={meter ? meter.aria : "上下文"}
        >
          {/* A phone shows the ring + percentage/count without the verbose 「上下文」 label; the words are in the panel it opens. */}
          {meter?.kind === "count" ? (
            <>
              <Ring pct={0} neutral />
              <span className="ca-ctx-text">上下文</span>
              <span className="ca-ctx-num">{meter.count}</span>
            </>
          ) : meter ? (
            <>
              <Ring pct={meter.pct} />
              <span className="ca-ctx-text">上下文</span>
              <span className="ca-ctx-num">{meter.pct}%</span>
            </>
          ) : (
            <>
              <Ring pct={0} />
              <span className="ca-ctx-text">上下文</span>
            </>
          )}
        </button>
      ) : (
        <button className={`rail-context ctx-rail-btn ${open ? "open" : ""}`} onClick={() => setOpen(!open)} aria-haspopup="dialog" aria-expanded={open} title="上下文用量与压缩上下文">
          {has ? (
            known ? (
              <>
                <span className="rail-main">{pct}% 已用</span>
                <span className="rail-dim">
                  {short(usage.used)} / {short(usage.size)}
                </span>
              </>
            ) : (
              <span className="rail-main" title={NO_WINDOW_NOTE}>
                已用 {short(usage.used)}
              </span>
            )
          ) : (
            <span className="rail-main muted">还没有报告用量</span>
          )}
          <Icon name="chevron" size={12} />
        </button>
      )}
      {open && narrow && (
        <AdaptiveSheet open title="上下文用量与压缩" onClose={() => setOpen(false)}>
          <div className="ctx-sheet-body">
            <ContextPopBody agent={agent} usage={has ? usage : null} compact={compact} />
          </div>
        </AdaptiveSheet>
      )}
      {open &&
        !narrow &&
        createPortal(
          <div ref={popRef} className="menu ctx-menu" role="dialog" aria-label="上下文用量与压缩" style={popStyle}>
            <ContextPopBody agent={agent} usage={has ? usage : null} compact={compact} />
          </div>,
          document.body,
        )}
    </div>
  );
}

function ContextPopBody({ agent, usage, compact }: { agent: Agent; usage: TranscriptUsage | null; compact: ReturnType<typeof useCompact> }) {
  const known = !!usage && usage.size > 0;
  const pct = known ? pctOf(usage) : 0;
  const t = usage?.tokens;
  const rows: [string, string][] = usage
    ? [
        ...(t
          ? ([
              ["本会话累计", short(t.total)],
              ["输入", `${short(t.input)}（缓存命中 ${t.input ? Math.round((t.cached_input / t.input) * 100) : 0}%）`],
              ["输出", `${short(t.output)}（推理 ${short(t.reasoning_output)}）`],
            ] as [string, string][])
          : []),
        ...(usage.cost_usd != null ? ([["花费", `$${usage.cost_usd.toFixed(4)}`]] as [string, string][]) : []),
      ]
    : [];
  const why = compact.busy ? undefined : compact.blocked;

  return (
    <>
      {usage ? (
        <>
          {known ? (
            <>
              <div className="ctx-menu-head">
                <strong>{pct}% 已用</strong>
                <span className="muted small">
                  {short(usage.used)} / {short(usage.size)} tokens
                </span>
              </div>
              <div className={`ctx-menu-bar ${pct >= 85 ? "danger" : pct >= 60 ? "warn" : "ok"}`} role="progressbar" aria-valuenow={pct} aria-valuemin={0} aria-valuemax={100} aria-label="上下文已用">
                <span style={{ width: `${pct}%` }} />
              </div>
            </>
          ) : (
            <div className="ctx-menu-head" title={NO_WINDOW_NOTE}>
              <strong>已用 {short(usage.used)} tokens</strong>
              <span className="muted small">{NO_WINDOW_NOTE}</span>
            </div>
          )}
          {rows.length > 0 && (
            <dl className="ctx-menu-rows">
              {rows.map(([k, v]) => (
                <div key={k}>
                  <dt>{k}</dt>
                  <dd>{v}</dd>
                </div>
              ))}
            </dl>
          )}
        </>
      ) : (
        <p className="ctx-menu-empty">还没有报告用量：{displayName(agent)} 跑完一轮后才有上下文数据。</p>
      )}
      <div className="ctx-menu-act">
        <button type="button" className="small" disabled={compact.busy || !!compact.blocked} onClick={() => void compact.compact()} title={compact.blocked ?? "让 agent 把历史压缩成摘要，腾出上下文"}>
          {compact.busy ? "压缩中…" : "压缩上下文"}
        </button>
        {why && <span className="ctx-why">{why}</span>}
        {compact.error && (
          <p className="ctx-error" role="alert" title={compact.error}>
            {compact.error}
          </p>
        )}
      </div>
    </>
  );
}

/** How full the context is, as the header's 18px ring. */
function Ring({ pct, neutral = false }: { pct: number; neutral?: boolean }) {
  const r = 7;
  const c = 2 * Math.PI * r;
  return (
    <svg className="ca-ctx-ring" width="18" height="18" viewBox="0 0 18 18" aria-hidden="true">
      <circle className="track" cx="9" cy="9" r={r} fill="none" strokeWidth="2.4" />
      {neutral && <circle className="dot" cx="9" cy="9" r="2.2" />}
      {pct > 0 && <circle className="fill" cx="9" cy="9" r={r} fill="none" strokeWidth="2.4" strokeDasharray={`${((c * pct) / 100).toFixed(1)} ${c.toFixed(1)}`} transform="rotate(-90 9 9)" strokeLinecap="round" />}
    </svg>
  );
}
