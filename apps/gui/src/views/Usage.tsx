import { useLayoutEffect, useRef, useState } from "react";
import type { UsageGroup } from "@bindings/UsageGroup";
import type { UsageSeriesGroup } from "@bindings/UsageSeriesGroup";
import type { UsageSeriesRange } from "@bindings/UsageSeriesRange";
import type { UsageSeriesDay } from "@bindings/UsageSeriesDay";
import { api } from "../api";
import { RankBars } from "../charts";
import { ErrorBox, InfoTip } from "../components";
import { useSharedHubResource } from "../hub";
import { useFeatureSupport } from "../lib/features";
import { compactUsage, comparison, niceScale, smoothPath } from "../lib/usage";
import { splitUsageNotes } from "../lib/usageNotes";
import { QuotaSection } from "./Quota";
import { NarrowBackButton } from "../shell/BackButton";
import "../usage.css";

const GROUPS: { by: UsageGroup; label: string }[] = [
  { by: "role", label: "按角色" },
  { by: "model", label: "按模型" },
  { by: "run", label: "按任务" },
  { by: "agent", label: "按智能体" },
];
const groups: { value: UsageSeriesGroup; label: string }[] = [
  { value: "total", label: "总计" },
  { value: "model", label: "模型" },
  { value: "origin", label: "来源" },
  { value: "agent", label: "智能体" },
  { value: "run", label: "任务" },
];
const ranges: { value: UsageSeriesRange; label: string }[] = [
  { value: "7d", label: "7 天" },
  { value: "30d", label: "30 天" },
  { value: "90d", label: "90 天" },
  { value: "all", label: "全部" },
];
const usd = (n: number) => `$${n.toFixed(4)}`;
const money = (n: number | null) => (n === null ? "—" : `$${n.toFixed(2)}`);
/** Responsive daily areas with mouse and keyboard details. */
function AreaChart({
  days,
  stacked,
  cost,
}: {
  days: UsageSeriesDay[];
  stacked: boolean;
  cost: boolean;
}) {
  const [hover, setHover] = useState<number>();
  const ref = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(600);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const observer = new ResizeObserver(([entry]) =>
      setWidth(Math.max(240, entry.contentRect.width)),
    );
    observer.observe(el);
    return () => observer.disconnect();
  }, []);
  const height = 260,
    left = 55,
    right = 24,
    top = 12,
    bottom = 32,
    plot = height - top - bottom;
  const values = days.map((d) =>
    cost ? [d.cost_usd ?? 0] : [d.cached_input, d.new_input, d.output],
  );
  const { top: max, step } = niceScale(
    Math.max(
      0,
      ...values.map((v) =>
        stacked ? v.reduce((a, b) => a + b, 0) : Math.max(...v),
      ),
    ),
  );
  const x = (i: number) =>
    left +
    (width - left - right) * (days.length === 1 ? 0.5 : i / (days.length - 1));
  const y = (v: number) => top + plot * (1 - v / max);
  const paths = (cost ? [0] : [0, 1, 2]).map((k) => {
    const upper = values.map((v, i) => ({
      x: x(i),
      y: y(stacked ? v.slice(0, k + 1).reduce((a, b) => a + b, 0) : v[k]),
    }));
    const lower = values
      .map((v, i) => ({
        x: x(i),
        y: y(stacked ? v.slice(0, k).reduce((a, b) => a + b, 0) : 0),
      }))
      .reverse();
    return `${smoothPath(upper)} L${lower[0]?.x ?? left},${lower[0]?.y ?? y(0)} ${smoothPath(lower).replace(/^M/, "L")} Z`;
  });
  const every = Math.max(1, Math.ceil(days.length / 7));
  const hoverDay = hover !== undefined ? days[hover] : undefined;
  const tipW = Math.min(200, Math.max(140, width - 16));
  const tipLeft = hover !== undefined ? Math.max(4, Math.min(width - tipW - 4, x(hover) - tipW / 2)) : 0;
  return (
    <div className="usage-chart-wrap" ref={ref}>
      <svg
        className="usage-svg"
        width={width}
        height={height}
        role="group"
        aria-label="按天用量图"
      >
        {Array.from(
          { length: Math.round(max / step) + 1 },
          (_, i) => i * step,
        ).map((v) => (
          <g key={v}>
            <line
              className="chart-grid"
              x1={left}
              x2={width - right}
              y1={y(v)}
              y2={y(v)}
            />
            <text
              className="chart-tick"
              x={left - 8}
              y={y(v)}
              textAnchor="end"
              dy=".32em"
            >
              {cost ? `$${v.toFixed(1)}` : compactUsage(v)}
            </text>
          </g>
        ))}
        {paths.map((d, k) => (
          <path key={k} d={d} className={`usage-area usage-area-${k}`} />
        ))}
        {hover !== undefined && (
          <line
            className="usage-marker"
            x1={x(hover)}
            x2={x(hover)}
            y1={top}
            y2={height - bottom}
          />
        )}
        {days.map((d, i) => (
          <g key={d.date}>
            {i % every === 0 && (
              <text
                className="chart-tick"
                x={x(i)}
                y={height - 7}
                textAnchor="middle"
              >
                {d.date.slice(5)}
              </text>
            )}
            <rect
              x={x(i) - (width - left - right) / Math.max(2, days.length) / 2}
              y={top}
              width={(width - left - right) / Math.max(1, days.length)}
              height={plot}
              fill="transparent"
              tabIndex={0}
              role="button"
              aria-label={`${d.date}，缓存读入 ${compactUsage(d.cached_input)}，新输入 ${compactUsage(d.new_input)}，输出 ${compactUsage(d.output)}，API 等价 ${money(d.cost_usd)}`}
              onFocus={() => setHover(i)}
              onBlur={() => setHover(undefined)}
              onMouseEnter={() => setHover(i)}
              onMouseLeave={() => setHover(undefined)}
              onClick={() => setHover((cur) => (cur === i ? undefined : i))}
            />
          </g>
        ))}
      </svg>
      {hoverDay && (
        <div className="usage-tip" style={{ left: tipLeft, width: tipW }}>
          <b>{hoverDay.date}</b> · 缓存读入{" "}
          {compactUsage(hoverDay.cached_input)} · 新输入{" "}
          {compactUsage(hoverDay.new_input)} · 输出{" "}
          {compactUsage(hoverDay.output)} · API 等价{" "}
          {money(hoverDay.cost_usd)}
        </div>
      )}
    </div>
  );
}
/** `YYYY-MM-DD` in local time, as the series writes its days. */
const dayKey = (d: Date) => `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;

/** API-equivalent spend since a day (inclusive); null when no day in it has a price. */
function spendSince(days: readonly UsageSeriesDay[], from: string): number | null {
  const priced = days.filter((d) => d.date >= from && d.cost_usd !== null);
  return priced.length ? priced.reduce((sum, d) => sum + (d.cost_usd ?? 0), 0) : null;
}

/** 今天 / 本周 / 本月, from a 90-day series so a whole calendar month always fits. */
function spendKpis(days: readonly UsageSeriesDay[], now = new Date()) {
  const monday = new Date(now.getFullYear(), now.getMonth(), now.getDate() - ((now.getDay() + 6) % 7));
  const first = new Date(now.getFullYear(), now.getMonth(), 1);
  return [
    { key: "today", label: "今天", value: spendSince(days, dayKey(now)) },
    { key: "week", label: "本周", value: spendSince(days, dayKey(monday)) },
    { key: "month", label: "本月", value: spendSince(days, dayKey(first)) },
  ];
}

/** The 工具 page's tabs (docs/design/v3/v3-d-tool.png); 用量 is this page, the rest are links. */
function ToolTabs() {
  const git = useFeatureSupport("git");
  const lessons = useFeatureSupport("lessons");
  const tabs = [
    { href: "#/usage", label: "用量", on: true, show: true },
    { href: "#/git", label: "Git", show: git.show && !git.disabled },
    { href: "#/expertise", label: "偏好", show: true },
    { href: "#/lessons", label: "经验", show: lessons.show && !lessons.disabled },
    { href: "#/extensions", label: "扩展", show: true },
    { href: "#/nodes", label: "节点", show: true },
  ].filter((t) => t.show);
  return (
    <nav className="ca-tool-tabs" aria-label="工具">
      {tabs.map((t) => (
        <a key={t.href} href={t.href} className={t.on ? "on" : undefined} aria-current={t.on ? "page" : undefined}>
          {t.label}
        </a>
      ))}
    </nav>
  );
}

/** 工具 → 用量: spend first, then the token series, quota and CrossAgents' own spend. */
export function UsageView() {
  const [by, setBy] = useState<UsageGroup>("role");
  const [range, setRange] = useState<UsageSeriesRange>("30d");
  const [group, setGroup] = useState<UsageSeriesGroup>("origin");
  const [source, setSource] = useState("all");
  const [stacked, setStacked] = useState(true);
  const [cost, setCost] = useState(true);
  const usage = useSharedHubResource(
    `usage:${by}`,
    () => api.usage(by),
    (e) => e.type === "agent.usage",
  );
  const series = useSharedHubResource(
    `usageSeries:${range}:${group}:${source}`,
    () => api.usageSeries(range, group, source),
    (e) => e.type === "agent.usage",
  );
  const quarter = useSharedHubResource(
    "usageSeries:90d:total:all",
    () => api.usageSeries("90d", "total", "all"),
    (e) => e.type === "agent.usage",
  );
  const rows = usage.data?.by === by ? usage.data.rows : undefined;
  const data = series.data,
    total = data?.total,
    tokens = total ? total.cached_input + total.new_input + total.output : 0;
  const delta = data ? comparison(tokens, data.previous_total) : null;
  const errors = data?.sources.filter((s) => s.error) ?? [];
  const notes = data ? splitUsageNotes(data.notes) : { info: [], warnings: [] };
  const kpis = quarter.data ? spendKpis(quarter.data.days) : undefined;
  const costTip = `按公开 API 价折算的估算${quarter.data?.unpriced_models.length ? `；未计价模型：${quarter.data.unpriced_models.join("、")}` : ""}`;
  const rangeLabel = range === "7d" ? "7 天" : range === "30d" ? "30 天" : "90 天";
  return (
    <>
      <div className="topbar ca-pg-phhead ca-only-narrow">
        <NarrowBackButton label="返回" />
        <h1 className="title">用量</h1>
      </div>
      <div className="ca-pg">
        <div className="ca-pg-in usage-page">
          <h1 className="ca-pg-title ca-only-wide">工具</h1>
          <ToolTabs />
          {kpis && (
            <div className="ca-tool-kpi" title={costTip}>
              {kpis.map((k) => (
                <div key={k.key}>
                  <span>{k.label}</span>
                  <b>{money(k.value)}</b>
                </div>
              ))}
            </div>
          )}
          {data && group !== "total" && data.first_day && (
            <div className="ca-tool-bars">
              <RankBars
                rows={data.groups.map((g) => ({
                  key: g.key,
                  label: g.label,
                  value: cost ? (g.cost_usd ?? 0) : g.cached_input + g.new_input + g.output,
                }))}
                format={cost ? (n) => money(n) : compactUsage}
              />
            </div>
          )}
          <div className="usage-controls">
            <select aria-label="来源" value={source} onChange={(e) => setSource(e.target.value)}>
              <option value="all">全部来源</option>
              {data?.sources.map((s) => (
                <option key={s.id} value={s.id}>
                  {s.error ? "⚠ " : ""}
                  {s.label}
                </option>
              ))}
            </select>
            <div className="v3-seg" role="group" aria-label="分组">
              {groups.map((g) => (
                <button key={g.value} type="button" className={group === g.value ? "on" : ""} aria-pressed={group === g.value} onClick={() => setGroup(g.value)}>
                  {g.label}
                </button>
              ))}
            </div>
            <div className="v3-seg" role="group" aria-label="时间范围">
              {ranges.map((r) => (
                <button key={r.value} type="button" className={range === r.value ? "on" : ""} aria-pressed={range === r.value} onClick={() => setRange(r.value)}>
                  {r.label}
                </button>
              ))}
            </div>
          </div>
          {errors.length > 0 && (
            <details className="usage-errors">
              <summary>部分来源读取失败（{errors.length}）</summary>
              {errors.map((s) => (
                <div key={s.id}>
                  {s.label}：{s.error}
                </div>
              ))}
            </details>
          )}
          <ErrorBox error={series.error} />
          {series.loading && <div className="usage-skeleton" aria-label="正在加载用量" />}
          {data && total && (
            <>
              <div className="usage-metrics">
                <div>
                  <span>Token</span>
                  <strong>{compactUsage(tokens)}</strong>
                  {range !== "all" && delta && (
                    <em className={tokens < (data.previous_total ?? 0) ? "down" : "up"}>
                      {delta} 较前 {rangeLabel}
                    </em>
                  )}
                  <small>
                    输入 {compactUsage(total.cached_input + total.new_input)}，输出 {compactUsage(total.output)}
                  </small>
                </div>
                <div>
                  <span>缓存命中</span>
                  <strong>
                    {total.cached_input + total.new_input ? Math.round((total.cached_input / (total.cached_input + total.new_input)) * 100) : 0}%
                  </strong>
                  <small>{compactUsage(total.cached_input)} 来自缓存</small>
                </div>
                <div>
                  <span>{total.turns === null ? "会话" : "轮数"}</span>
                  <strong>{compactUsage(total.turns ?? total.sessions)}</strong>
                  <small>日均 {((total.turns ?? total.sessions) / Math.max(1, data.days.length)).toFixed(1)}</small>
                </div>
                <div>
                  <span className="usage-metric-label">
                    最大一次
                    <InfoTip
                      text={total.max_request === null ? notes.info.join("；") || "暂未统计到逐次调用详情" : "单次请求的输入与输出 Token 之和"}
                    />
                  </span>
                  <strong>{total.max_request === null ? "—" : compactUsage(total.max_request)}</strong>
                </div>
                <div>
                  <span className="usage-metric-label">
                    API 等价
                    <InfoTip text={`按公开 API 价折算的估算${data.unpriced_models.length ? `；未计价模型：${data.unpriced_models.join("、")}` : ""}`} />
                  </span>
                  <strong>{money(total.cost_usd)}</strong>
                </div>
              </div>
              {!data.first_day ? (
                <div className="usage-empty">还没有用量。数据来自各厂商的本地会话日志。</div>
              ) : (
                <section className="usage-card">
                  <div className="usage-chart-head">
                    <div className="usage-legend">
                      {(cost ? ["API 等价"] : ["缓存读入", "新输入", "输出"]).map((label, i) => (
                        <span key={label}>
                          <i className={`usage-dot usage-dot-${i}`} />
                          {label}
                        </span>
                      ))}
                      {notes.info.length > 0 && <InfoTip text={notes.info.join("；")} label="统计口径说明" />}
                    </div>
                    <div className="v3-seg" role="group" aria-label="画法">
                      <button type="button" className={!stacked ? "on" : ""} aria-pressed={!stacked} onClick={() => setStacked(false)}>
                        曲线
                      </button>
                      <button type="button" className={stacked ? "on" : ""} aria-pressed={stacked} onClick={() => setStacked(true)}>
                        堆叠
                      </button>
                    </div>
                    <div className="v3-seg" role="group" aria-label="单位">
                      <button type="button" className={!cost ? "on" : ""} aria-pressed={!cost} onClick={() => setCost(false)}>
                        Token
                      </button>
                      <button type="button" className={cost ? "on" : ""} aria-pressed={cost} onClick={() => setCost(true)}>
                        API 等价
                      </button>
                    </div>
                  </div>
                  <AreaChart days={data.days} stacked={stacked} cost={cost} />
                </section>
              )}
              {notes.warnings.map((note, i) => (
                <p className="usage-note" key={i}>
                  {note}
                </p>
              ))}
            </>
          )}
          <QuotaSection />
          <section className="settings-section ca-tool-spend">
            <div className="settings-head">
              <h2>CrossAgents 里的花费</h2>
              {usage.data && <span className="ca-tool-spend-total">{usd(usage.data.total_cost_usd)}</span>}
              <div className="spacer" />
              <div className="v3-seg" role="group" aria-label="花费分组">
                {GROUPS.map((g) => (
                  <button key={g.by} type="button" className={g.by === by ? "on" : ""} aria-pressed={g.by === by} onClick={() => setBy(g.by)}>
                    {g.label}
                  </button>
                ))}
              </div>
            </div>
            <ErrorBox error={usage.error} />
            {rows && !rows.length && <div className="ca-pg-quiet">还没有用量记录。</div>}
            {rows && rows.some((r) => r.cost_reported && r.cost_usd > 0) && (
              <RankBars
                rows={rows
                  .filter((r) => r.cost_reported)
                  .map((r) => ({
                    key: r.key,
                    label: r.key,
                    value: r.cost_usd,
                  }))}
                format={(n) => `$${n.toFixed(n >= 10 ? 1 : 2)}`}
              />
            )}
            {rows && rows.length > 0 && (
              <div className="table-scroll">
                <table className="table ca-tool-table">
                  <thead>
                    <tr>
                      <th>{by === "run" ? "任务" : by === "agent" ? "智能体" : by === "model" ? "模型" : "角色"}</th>
                      <th className="num">智能体数</th>
                      <th className="num">会话</th>
                      <th className="num">成本</th>
                      <th className="num">峰值上下文</th>
                    </tr>
                  </thead>
                  <tbody>
                    {rows.map((row) => (
                      <tr key={row.key}>
                        <td>
                          {by === "run" ? (
                            <a href={`#/runs/${row.key}`}>{row.key}</a>
                          ) : by === "agent" ? (
                            <a href={`#/s/${encodeURIComponent(row.key)}`}>{row.key}</a>
                          ) : (
                            row.key
                          )}
                        </td>
                        <td className="num">{row.agents}</td>
                        <td className="num">{row.sessions}</td>
                        <td className="num">{row.cost_reported ? usd(row.cost_usd) : <span className="muted">未上报</span>}</td>
                        <td className="num">{row.peak_context.toLocaleString()}</td>
                      </tr>
                    ))}
                  </tbody>
                  <tfoot>
                    <tr>
                      <td>合计</td>
                      <td />
                      <td />
                      <td className="num">{usd(usage.data!.total_cost_usd)}</td>
                      <td />
                    </tr>
                  </tfoot>
                </table>
              </div>
            )}
          </section>
        </div>
      </div>
    </>
  );
}
