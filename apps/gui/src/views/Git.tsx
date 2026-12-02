// The Git page (`#/settings/git/<project dir>`): one project's repository, read-only.
// Three independently collapsible and resizable panes on desktop: branches | commit graph | commit
// details & diff; segmented tabs on narrow screens (`< 720px`).

import { useEffect, useMemo, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";
import {
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  PanelLeftClose,
  PanelLeftOpen,
  PanelRightClose,
  PanelRightOpen,
} from "lucide-react";
import type { Agent } from "@bindings/Agent";
import type { GitBranch } from "@bindings/GitBranch";
import type { GitStatusEntry } from "@bindings/GitStatusEntry";
import { api, ApiError, type FileScope } from "../api";
import { navigate } from "../router";
import { ErrorBox } from "../ui";
import { when as ago, full as time } from "../lib/time";
import { ChangeStat, DiffView } from "../diffview";
import { openFile } from "../FileViewer";
import { GitGraphView } from "../gitgraph";
import { useSharedHubResource } from "../hubCacheStore";
import type { Event as HubEvent } from "@bindings/Event";
import { parseDiff } from "../lib/diff";
import { pickProject, projectRepos, repoOptions, samePath } from "../lib/gitRepos";
import "../git.css";

/** Work in the repository may have moved it on: a turn ended, a task changed state. */
const relevant = (e: HubEvent) => e.type === "agent.turn_completed" || e.type === "task.status_changed" || e.type === "run.status_changed";

const BRANCHES_WIDTH_KEY = "crossagents.git.branchesWidth";
const DETAIL_WIDTH_KEY = "crossagents.git.detailWidth";
const BRANCHES_COLLAPSED_KEY = "crossagents.git.branchesCollapsed";
const GRAPH_COLLAPSED_KEY = "crossagents.git.graphCollapsed";
const DETAIL_COLLAPSED_KEY = "crossagents.git.detailCollapsed";

const BRANCHES_MIN = 140;
const BRANCHES_MAX = 400;
const DETAIL_MIN = 240;
const DETAIL_MAX = 760;

type MobileTab = "branches" | "graph" | "detail";

function readNum(key: string, min: number, max: number): number | null {
  try {
    const n = Number(localStorage.getItem(key));
    return Number.isFinite(n) && n >= min && n <= max ? n : null;
  } catch { return null; }
}
function writeNum(key: string, value: number | null) {
  try {
    if (value === null) localStorage.removeItem(key);
    else localStorage.setItem(key, String(Math.round(value)));
  } catch { /* ignore */ }
}
function readBool(key: string): boolean {
  try { return localStorage.getItem(key) === "1"; } catch { return false; }
}
function writeBool(key: string, value: boolean) {
  try { localStorage.setItem(key, value ? "1" : "0"); } catch { /* ignore */ }
}

async function gitRequest<T>(request: Promise<T>): Promise<T> {
  try {
    return await request;
  } catch (err) {
    if (err instanceof ApiError) {
      if (err.code === "forbidden") throw new Error("路径不在 hub 已知的项目中。");
      if (err.code === "conflict") throw new Error("这个项目不是 git 仓库。");
    }
    throw err;
  }
}

type Projects = { paths: string[]; agents: Agent[] };

/** The hub's directories (agents' working directories, runs' repositories) minus CrossAgents' internal ones. */
async function loadProjects(): Promise<Projects> {
  const [agents, runs] = await Promise.all([api.listAgents(), api.listRuns()]);
  const paths = projectRepos([...agents.agents.map((a) => a.cwd), ...runs.runs.map((r) => r.repo)]);
  return { paths, agents: agents.agents };
}

export function GitView({ path }: { path?: string }) {
  const projects = useSharedHubResource("gitProjects", loadProjects, (e) => e.type === "agent.created" || e.type === "run.created");
  const repos = projects.data?.paths ?? [];
  const current = pickProject(path, repos);
  const options = repoOptions(repos);

  return (
    <div className="git-wrap">
      <div className="setting-card git-card">
        <div className="git-top">
          {projects.data && repos.length > 0 && (
            <select aria-label="项目" className="git-project" value={current ?? ""} onChange={(e) => navigate("settings", "git", e.target.value)}>
              {current && !repos.some((p) => samePath(p, current)) && <option value={current} title={current}>{repoOptions([current])[0].label}</option>}
              {options.map((o) => <option key={o.path} value={o.path} title={o.path}>{o.label}</option>)}
            </select>
          )}
          {current && <StatusBar path={current} />}
        </div>
        {projects.error && !projects.data && <ErrorBox error={projects.error} />}
        {!current && projects.data && <p className="muted git-empty">还没有项目</p>}
        {!current && !projects.data && !projects.error && <p className="muted small git-empty">加载项目…</p>}
        {current && <Repository key={current} path={current} agents={projects.data?.agents ?? []} />}
      </div>
    </div>
  );
}

const STATE_WORD: Record<string, string> = { modified: "修改", added: "新增", deleted: "删除", renamed: "重命名", copied: "复制", type_changed: "类型变更", unmerged: "冲突", unknown: "未知" };

function entryWord(e: GitStatusEntry): string {
  if (e.conflicted) return "冲突";
  if (e.untracked) return "未跟踪";
  const side = e.index !== "unchanged" ? e.index : e.worktree;
  return STATE_WORD[side] ?? side;
}

/** Branch, upstream, ahead/behind, and how many changes are not committed. */
function StatusBar({ path }: { path: string }) {
  const status = useSharedHubResource(`gitStatus:${path}`, () => gitRequest(api.gitStatus(path)), relevant);
  const [open, setOpen] = useState(false);
  useEffect(() => setOpen(false), [path]);
  if (status.error && !status.data) return <span className="chip warn small wrap" title={status.error}>{status.error}</span>;
  if (!status.data) return <span className="muted small">读取状态…</span>;
  const s = status.data;
  const n = s.entries.length;
  return (
    <div className="git-status small">
      <span className="git-status-branch">{s.branch ? <><span className="muted">分支</span> <b>{s.branch}</b></> : <span className="chip warn">HEAD 游离</span>}</span>
      {s.upstream && <span className="muted">跟踪 {s.upstream}</span>}
      {s.ahead > 0 && <span className="git-ab" title={`比上游多 ${s.ahead} 个提交`}>↑{s.ahead}</span>}
      {s.behind > 0 && <span className="git-ab" title={`比上游少 ${s.behind} 个提交`}>↓{s.behind}</span>}
      <span className="git-dirty-wrap">
        <button type="button" className={`git-dirty ${n ? "dirty" : "clean"}`} aria-expanded={open} disabled={!n} onClick={() => setOpen(!open)}>
          {n ? `${n} 处未提交改动` : "工作区干净"}
        </button>
        {open && n > 0 && (
          <div className="git-dirty-list" role="list">
            {s.entries.map((e) => (
              <div key={e.path} className="git-dirty-item" role="listitem">
                <span className={`git-state ${e.untracked ? "untracked" : e.conflicted ? "conflicted" : e.index !== "unchanged" ? e.index : e.worktree}`}>{entryWord(e)}</span>
                <code title={e.orig_path ? `${e.orig_path} → ${e.path}` : e.path}>{e.orig_path ? `${e.orig_path} → ${e.path}` : e.path}</code>
                {e.index !== "unchanged" && <span className="muted">已暂存</span>}
              </div>
            ))}
          </div>
        )}
      </span>
      <button type="button" className="ghost small" onClick={status.reload} title="重新读取">刷新</button>
    </div>
  );
}

function Repository({ path, agents }: { path: string; agents: Agent[] }) {
  const branches = useSharedHubResource(`gitBranches:${path}`, () => gitRequest(api.gitBranches(path)), relevant);
  const graph = useSharedHubResource(`gitGraph:${path}`, () => gitRequest(api.gitGraph(path, 300)), relevant);
  const [picked, setPicked] = useState<string>();
  const [mobileTab, setMobileTab] = useState<MobileTab>("graph");
  const [branchesWidth, setBranchesWidth] = useState<number | null>(() => readNum(BRANCHES_WIDTH_KEY, BRANCHES_MIN, BRANCHES_MAX));
  const [detailWidth, setDetailWidth] = useState<number | null>(() => readNum(DETAIL_WIDTH_KEY, DETAIL_MIN, DETAIL_MAX));
  const [branchesCollapsed, setBranchesCollapsed] = useState(() => readBool(BRANCHES_COLLAPSED_KEY));
  const [graphCollapsed, setGraphCollapsed] = useState(() => readBool(GRAPH_COLLAPSED_KEY));
  const [detailCollapsed, setDetailCollapsed] = useState(() => readBool(DETAIL_COLLAPSED_KEY));
  const bodyRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const el = bodyRef.current;
    if (!el) return;
    if (branchesWidth === null) el.style.removeProperty("--git-branches-width");
    else el.style.setProperty("--git-branches-width", `${branchesWidth}px`);
    if (detailWidth === null) el.style.removeProperty("--git-detail-width");
    else el.style.setProperty("--git-detail-width", `${detailWidth}px`);
  }, [branchesWidth, detailWidth]);

  const togglePane = (pane: MobileTab, collapsed: boolean) => {
    if (pane === "branches") { setBranchesCollapsed(collapsed); writeBool(BRANCHES_COLLAPSED_KEY, collapsed); }
    else if (pane === "graph") { setGraphCollapsed(collapsed); writeBool(GRAPH_COLLAPSED_KEY, collapsed); }
    else { setDetailCollapsed(collapsed); writeBool(DETAIL_COLLAPSED_KEY, collapsed); }
  };

  const startResize = (which: "branches" | "detail") => (e: ReactPointerEvent<HTMLDivElement>) => {
    const bodyEl = bodyRef.current;
    if (!bodyEl || e.button !== 0) return;
    e.preventDefault();
    const box = bodyEl.getBoundingClientRect();
    document.body.classList.add("col-resizing");
    const move = (ev: PointerEvent) => {
      if (which === "branches") {
        const next = Math.min(Math.min(BRANCHES_MAX, Math.max(BRANCHES_MIN, box.width - 260)), Math.max(BRANCHES_MIN, ev.clientX - box.left));
        setBranchesWidth(next);
        writeNum(BRANCHES_WIDTH_KEY, next);
      } else {
        const next = Math.min(Math.min(DETAIL_MAX, Math.max(DETAIL_MIN, box.width - 260)), Math.max(DETAIL_MIN, box.right - ev.clientX));
        setDetailWidth(next);
        writeNum(DETAIL_WIDTH_KEY, next);
      }
    };
    const up = () => {
      document.body.classList.remove("col-resizing");
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
  };

  // Until something is picked, the commit HEAD is at.
  const shown = picked ?? branches.data?.head_sha ?? graph.data?.commits[0]?.sha;
  const owner = agents.find((a) => samePath(a.cwd, path));
  const fileScope: FileScope | undefined = owner ? { kind: "agent", agent: owner.id } : undefined;
  const known = useMemo(() => new Set(graph.data?.commits.map((c) => c.sha) ?? []), [graph.data]);

  const error = graph.error && !graph.data ? graph.error : undefined;
  if (error) return <div className="git-error"><ErrorBox error={error} /></div>;

  const openPanes = Number(!branchesCollapsed) + Number(!graphCollapsed) + Number(!detailCollapsed);
  const branchesFill = !branchesCollapsed && graphCollapsed && detailCollapsed;
  const detailFill = !detailCollapsed && graphCollapsed;
  const branchCount = branches.data?.branches.length ?? 0;
  const commitCount = graph.data?.commits.length ?? 0;

  return (
    <>
      <div className="git-mobile-tabs" role="tablist" aria-label="Git 面板">
        {([["branches", `分支${branchCount ? ` (${branchCount})` : ""}`], ["graph", `提交图${commitCount ? ` (${commitCount})` : ""}`], ["detail", "详情"]] as const).map(([key, label]) => (
          <button key={key} type="button" role="tab" aria-selected={mobileTab === key} className={mobileTab === key ? "active" : ""} onClick={() => setMobileTab(key)}>
            {label}
          </button>
        ))}
      </div>

      <div ref={bodyRef} className="git-body" data-mobile-tab={mobileTab}>
        {/* Pane 1: 分支 */}
        <aside className={`git-pane git-pane-branches${branchesCollapsed ? " is-collapsed" : ""}${branchesFill ? " git-pane-fill" : ""}${mobileTab === "branches" ? " is-mobile-active" : ""}`} aria-label="分支">
          {branchesCollapsed ? (
            <button type="button" className="git-pane-rail" onClick={() => togglePane("branches", false)} title="展开分支" aria-label="展开分支">
              <PanelLeftOpen size={14} aria-hidden="true" /><span className="git-rail-label">分支</span>
            </button>
          ) : (
            <>
              <div className="git-pane-head">
                <span className="git-pane-title">分支</span>
                {branchCount > 0 && <span className="chip small muted">{branchCount}</span>}
                <span className="spacer" />
                <button type="button" className="ghost icon git-pane-toggle" disabled={openPanes <= 1} onClick={() => togglePane("branches", true)} title={openPanes <= 1 ? "至少保留一个展开的面板" : "收起分支"} aria-label="收起分支">
                  <PanelLeftClose size={14} aria-hidden="true" />
                </button>
              </div>
              <div className="git-pane-body">
                {branches.error && !branches.data && <ErrorBox error={branches.error} />}
                {!branches.data && !branches.error && <p className="muted small">加载分支…</p>}
                {branches.data && (
                  <>
                    <BranchList title="本地分支" list={branches.data.branches.filter((b) => !b.remote)} picked={shown} onPick={(sha) => { setPicked(sha); setMobileTab("graph"); }} />
                    <BranchList title="远程分支" list={branches.data.branches.filter((b) => b.remote)} picked={shown} onPick={(sha) => { setPicked(sha); setMobileTab("graph"); }} />
                  </>
                )}
              </div>
            </>
          )}
        </aside>

        {!branchesCollapsed && !graphCollapsed && (
          <div className="git-resizer" role="separator" aria-orientation="vertical" title="拖动调整分支栏宽度，双击还原" onPointerDown={startResize("branches")} onDoubleClick={() => { setBranchesWidth(null); writeNum(BRANCHES_WIDTH_KEY, null); }} />
        )}

        {/* Pane 2: 提交图 */}
        <section className={`git-pane git-pane-graph${graphCollapsed ? " is-collapsed" : ""}${mobileTab === "graph" ? " is-mobile-active" : ""}`} aria-label="提交图">
          {graphCollapsed ? (
            <button type="button" className="git-pane-rail" onClick={() => togglePane("graph", false)} title="展开提交图" aria-label="展开提交图">
              <ChevronRight size={14} aria-hidden="true" /><span className="git-rail-label">提交图</span>
            </button>
          ) : (
            <>
              <div className="git-pane-head">
                <span className="git-pane-title">提交图</span>
                {commitCount > 0 && <span className="chip small muted">{commitCount}</span>}
                <span className="spacer" />
                <button type="button" className="ghost icon git-pane-toggle" disabled={openPanes <= 1} onClick={() => togglePane("graph", true)} title={openPanes <= 1 ? "至少保留一个展开的面板" : "收起提交图"} aria-label="收起提交图">
                  <ChevronLeft size={14} aria-hidden="true" />
                </button>
              </div>
              <div className="git-pane-body git-graph-body">
                {!graph.data ? <p className="muted small">加载提交图…</p> : <GitGraphView graph={graph.data} picked={shown} onPick={(sha) => { setPicked(sha); setMobileTab("detail"); }} />}
              </div>
            </>
          )}
        </section>

        {!detailCollapsed && (!graphCollapsed || !branchesCollapsed) && (
          <div className="git-resizer" role="separator" aria-orientation="vertical" title="拖动调整详情栏宽度，双击还原" onPointerDown={startResize("detail")} onDoubleClick={() => { setDetailWidth(null); writeNum(DETAIL_WIDTH_KEY, null); }} />
        )}

        {/* Pane 3: 提交详情与改动 */}
        <section className={`git-pane git-pane-detail${detailCollapsed ? " is-collapsed" : ""}${detailFill ? " git-pane-fill" : ""}${mobileTab === "detail" ? " is-mobile-active" : ""}`} aria-label="提交详情与改动">
          {detailCollapsed ? (
            <button type="button" className="git-pane-rail" onClick={() => togglePane("detail", false)} title="展开提交详情" aria-label="展开提交详情">
              <PanelRightOpen size={14} aria-hidden="true" /><span className="git-rail-label">详情</span>
            </button>
          ) : (
            <>
              <div className="git-pane-head">
                <span className="git-pane-title">提交详情与改动</span>
                {shown && <code className="git-pane-sha">{shown.slice(0, 7)}</code>}
                <span className="spacer" />
                <button type="button" className="ghost icon git-pane-toggle" disabled={openPanes <= 1} onClick={() => togglePane("detail", true)} title={openPanes <= 1 ? "至少保留一个展开的面板" : "收起提交详情"} aria-label="收起提交详情">
                  <PanelRightClose size={14} aria-hidden="true" />
                </button>
              </div>
              <div className="git-pane-body">
                {shown ? <CommitDetail path={path} sha={shown} known={known} onPick={setPicked} fileScope={fileScope} /> : <p className="muted small">选一个提交看它的详情。</p>}
              </div>
            </>
          )}
        </section>
      </div>
    </>
  );
}

function BranchList({ title, list, picked, onPick }: { title: string; list: GitBranch[]; picked?: string; onPick: (sha: string) => void }) {
  const [open, setOpen] = useState(true);
  return (
    <div className="git-branch-group">
      <button type="button" className="git-group-toggle" aria-expanded={open} onClick={() => setOpen((v) => !v)}>
        {open ? <ChevronDown size={13} aria-hidden="true" /> : <ChevronRight size={13} aria-hidden="true" />}
        <span>{title}</span>
        <span className="muted">{list.length}</span>
      </button>
      {open && (
        <>
          {!list.length && <p className="muted small git-group-empty">没有</p>}
          {list.map((b) => {
            const detail = [
              `${b.name}${b.upstream ? ` → ${b.upstream}` : ""}`,
              b.ahead > 0 ? `比上游多 ${b.ahead} 个提交` : "",
              b.behind > 0 ? `比上游少 ${b.behind} 个提交` : "",
              !b.remote && !b.upstream ? "没有上游分支（仅本地）" : "",
              b.sha,
            ]
              .filter(Boolean)
              .join("\n");
            return (
              <button
                key={b.name}
                type="button"
                className={`git-branch ${b.current ? "current" : ""} ${picked === b.sha ? "active" : ""}`}
                onClick={() => onPick(b.sha)}
                title={detail}
              >
                <span className="git-branch-name">{b.name}</span>
                {b.current && <span className="git-head-chip">HEAD</span>}
                {b.ahead > 0 && <span className="git-ab">↑{b.ahead}</span>}
                {b.behind > 0 && <span className="git-ab">↓{b.behind}</span>}
                {!b.remote && !b.upstream && <span className="muted small">仅本地</span>}
              </button>
            );
          })}
        </>
      )}
    </div>
  );
}

function CommitDetail({ path, sha, known, onPick, fileScope }: { path: string; sha: string; known: Set<string>; onPick: (sha: string) => void; fileScope?: FileScope }) {
  const commit = useSharedHubResource(`gitCommit:${path}:${sha}`, () => gitRequest(api.gitCommit(path, sha)), () => false);
  const changes = useSharedHubResource(`gitCommitDiff:${path}:${sha}`, () => gitRequest(api.gitCommitDiff(path, sha)), () => false);
  const files = useMemo(() => (changes.data ? parseDiff(changes.data.diff) : []), [changes.data]);
  const [infoOpen, setInfoOpen] = useState(true);
  const [diffOpen, setDiffOpen] = useState(true);
  const c = commit.data;
  const body = c ? c.message.slice(c.subject.length).trim() : "";

  return (
    <div className="git-commit">
      <div className="git-section">
        <button type="button" className="git-group-toggle" aria-expanded={infoOpen} onClick={() => setInfoOpen((v) => !v)}>
          {infoOpen ? <ChevronDown size={13} aria-hidden="true" /> : <ChevronRight size={13} aria-hidden="true" />}
          <span>提交信息</span>
        </button>
        {infoOpen && (
          <div className="git-section-body">
            {commit.error && <ErrorBox error={commit.error} />}
            {!c && !commit.error && <p className="muted small">加载提交…</p>}
            {c && (
              <div className="git-commit-head">
                <div className="git-commit-subject">{c.subject || "（无标题）"}</div>
                {body && <pre className="git-commit-body">{body}</pre>}
                <dl className="git-commit-meta small">
                  <dt>作者</dt><dd>{c.author} <span className="muted">&lt;{c.author_email}&gt;</span></dd>
                  <dt>时间</dt><dd title={time(c.time)}>{time(c.time)} <span className="muted">（{ago(c.time)}）</span></dd>
                  <dt>提交</dt><dd><code>{c.sha}</code></dd>
                  <dt>父提交</dt>
                  <dd className="git-parents">
                    {!c.parents.length && <span className="muted">无（第一个提交）</span>}
                    {c.parents.map((p) => (known.has(p) ? <button key={p} type="button" className="link" onClick={() => onPick(p)}><code>{p.slice(0, 7)}</code></button> : <code key={p}>{p.slice(0, 7)}</code>))}
                    {c.parents.length > 1 && <span className="muted">（合并，改动对比第一个父提交）</span>}
                  </dd>
                </dl>
              </div>
            )}
          </div>
        )}
      </div>

      <div className="git-section">
        <div className="git-section-head">
          <button type="button" className="git-group-toggle" aria-expanded={diffOpen} onClick={() => setDiffOpen((v) => !v)}>
            {diffOpen ? <ChevronDown size={13} aria-hidden="true" /> : <ChevronRight size={13} aria-hidden="true" />}
            <span>改动文件</span>
            {changes.data && <span className="muted">{files.length} 个</span>}
          </button>
          {changes.data && files.length > 0 && <span className="small"><ChangeStat files={files} /></span>}
          {changes.data?.truncated && <span className="chip warn small">已截断</span>}
        </div>
        {diffOpen && (
          <div className="git-section-body">
            {changes.error && <ErrorBox error={changes.error} />}
            {!changes.data && !changes.error && <p className="muted small">加载改动…</p>}
            {changes.data && (files.length
              ? <DiffView files={files} onOpenFile={fileScope ? (p) => openFile({ scope: fileScope, path: p }) : undefined} />
              : <p className="muted small">这个提交没有改文件。</p>)}
          </div>
        )}
      </div>
    </div>
  );
}
