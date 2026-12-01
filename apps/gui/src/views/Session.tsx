import { NarrowBackButton } from "../shell/BackButton";
import { writeClipboard } from "../lib/clipboard";
import { isImeEvent } from "../lib/ime";
import { useBackHandler } from "../lib/useBackHandler";
import { isTouchPrimary } from "../lib/useInputMode";
import { createContext, memo, useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type ReactNode, type RefObject } from "react";
import { shortcut, shortcutPlatform } from "../lib/shortcuts";
import type { Agent } from "@bindings/Agent";
import type { Capabilities } from "@bindings/Capabilities";
import type { Run } from "@bindings/Run";
import type { RunDetail } from "@bindings/RunDetail";
import type { RunStatus } from "@bindings/RunStatus";
import type { Handoff } from "@bindings/Handoff";
import type { ModelSwitch } from "@bindings/ModelSwitch";
import type { TranscriptUsage } from "@bindings/TranscriptUsage";
import { useDelivery, usePulse, view } from "../activity";
import { api, errorText } from "../api";
import { TurnFiles } from "../attach";
import { HandoffLine } from "../handoff";
import { dismiss as dismissMessage, retry as retryMessage, useOutbox, type Outgoing } from "../outbox";
import { ACTIVE_RUN, navigate, useRunTree, useRunsLedBy } from "../App";
import { AgentImageContext, Avatar, ErrorBox, FileScopeProvider, Icon, type IconName, loadAgentImage, type ImageLoad, OneLine, agentModel, beyondFirstLine, displayName, firstLine, firstSentence, relationKind, time, useAgents, useFileScope, useSpeakerName, useWorkGroupMembers, vendorName } from "../components";
import { chatTitleOf, conversationName, goesByName } from "../lib/workGroup";
import { Image as ImageIcon } from "lucide-react";
import { extractToolImagePaths, extractToolImages } from "../lib/toolimages";
import { ToolImages } from "../toolimages";
import { StepProducts } from "../stepproducts";
import { ChangeStat, DiffView } from "../diffview";
import { parseDiff, tailLines, type DiffFile } from "../lib/diff";
import { errorHint } from "../lib/errors";
import { isModerationError } from "../lib/moderation";
import { fields, plainText, toolChanges, toolError, toolFailed, toolShowsStat } from "../lib/toolcall";
import { DEFAULT_EFFORT_LABEL, effortLabel, prettyModel } from "../lib/models";
import { clock, range } from "../lib/time";
import { useRunSideResize } from "./useRailResize";
import { ResizeBar } from "../ui/ResizeBar";
import { ProfileCard } from "../ui/ProfileCard";
import { InfoRail, RAIL_ROOM, SIDE_ROOM, toggleRail, useRail } from "../rail";
import { ScrollThumb } from "../scrollthumb";
import { TurnMap, type MapEntry } from "../turnmap";
import { closeTools, focusSession, isTermTab, openTool, toggleTools, useLayout } from "../panes";
import { shownTab } from "../lib/docks";
import { terminalsAvailable, toggleTerminal, useTabShows, useTerminalScope } from "../terminal";
import { usePlatform } from "../platform";
import { useSidebar } from "../titlebar";
import { useIsNarrow } from "../lib/layout";
import { planWaitsForPerson } from "../lib/policy";
import { runState, taskState } from "../lib/taskState";
import { QUIET_AFTER, actionOf, duration, failed, liveActivity, liveNow, quietSeconds, stepLine, workGroups, type ActionTool, type Step } from "../lib/workGroups";
import { LiveExtras, quietBaseline, type LiveTurn } from "../liveTurn";
import { ChevronRight, Ellipsis } from "lucide-react";
import { PeerMessage, useArmed } from "../parts";
import { isRunActive } from "../runTree";
import { toolCallNeedsDetail, turnExtras, useSession, useToolCallDetail, type TranscriptItem, type TranscriptTurn } from "../session";
import { reasonText } from "../lib/delivery";
import { StopRunButton, TeamPanel } from "./RunSide";
import { dismissNotice, useNotices } from "../notices";
import { QuestionCards, useQuestions } from "../questions";
import { lookupQuestion, pending } from "../lib/questionRoute";
import { replaceNavigate } from "../router";
import "./sessiontools.css";
import "./session-polish.css";
import { workDecisions, type WorkDecision } from "../lib/workNotes";
import { NeedsYouStrip, RunStrip } from "../strips";
import { useHubData } from "../hub";
import { isRemoteNodeId, normalizeNodeOs, useNodes } from "../nodes";
import { OsIcon } from "../osIcon";
import { ContextUsageButton } from "../contextusage";
import { agentStateWord, answerOf, inConversation, inNextUp, questionsFrom, type AnsweredQuestion } from "../lib/conversation";
import { segmentAnchor, segmentsOf, type SegmentMark } from "../lib/segments";
import { pinKey, togglePinned, usePinned } from "../lib/pins";
import { homeOf, isChat, wsKey } from "../workspace";
import { ProfileEditor } from "./Agents";
import { Composer, QueuePanel } from "./SessionComposer";
import { AgentText, Bubble, CiteContext, fromPerson, PersonMessage } from "./SessionMessage";
import { SteerItem, TurnEnded } from "./SessionSteer";
import { SessionModeration } from "./SessionModeration";

/**
 * The latest started turn, when it failed because the gateway's content moderation refused the
 * context: its error item says so, or the agent's own error does while it is in error. A later
 * turn that went through means the reminder has done its job and is gone.
 */
function moderationTurn(turns: TranscriptTurn[], status: Agent["status"], error?: string): TranscriptTurn | undefined {
  const last = turns.filter((turn) => !!turn.started_at).at(-1);
  if (!last) return undefined;
  const fromItems = last.items.some((item) => item.type === "error" && isModerationError(item.message));
  return fromItems || (status === "error" && isModerationError(error)) ? last : undefined;
}

/** Which of a session's active tasks it is on now: running, then review / verification, then the rest. */
function rankTask(status: RunDetail["tasks"][number]["status"]): number {
  return status === "running" ? 0 : status === "reviewing" || status === "verifying" ? 1 : 2;
}

/**
 * What the pane's own header needs to know about the side slot: whether the rail is a drawer
 * (too narrow to sit beside the conversation), whether it is open, and how to open it. A header
 * that carries the run's facts uses this for its 面板 button; nothing is moved back into the
 * conversation when the rail does not fit.
 */
const SideSlot = createContext<{ narrow: boolean; open: boolean; toggle: () => void; canShowRail: boolean; railLabel: string }>({
  narrow: false,
  open: false,
  toggle: () => {},
  canShowRail: false,
  railLabel: "信息栏",
});

export const useSideSlot = () => useContext(SideSlot);

/**
 * One round of a work group, marked where it began in the continuous conversation:
 * `n` counts from 1, `at` is the round's `created_at`.
 */
export type RoundMark = { id: string; n: number; title: string; status: RunStatus; at: string };

/**
 * A conversation with one agent. The run page shows its lead's conversation through this
 * view: `header` replaces the agent's header, `top` comes before the
 * messages, `bottom` after them, and `side` takes the rail beside them — or, when the window
 * is too narrow for that, a drawer the header opens. `side` never joins the conversation.
 * `rounds` draws a separator where each of a work group's rounds began.
 */
export function SessionView({
  name,
  onClose,
  onClosePane,
  questionId,
  focusMessageId,
  focusSegment,
  head,
  top,
  bottom,
  side: sideProp,
  sideLabel: sideLabelProp = "侧栏",
  rounds,
}: {
  name: string;
  questionId?: string;
  focusMessageId?: string;
  /** A task whose segment of this conversation to scroll to (`#/s/<agent>/segment/<task>`). */
  focusSegment?: string;
  onClose?: () => void;
  /** Closes this conversation's half of a split; unlike `onClose`, it is still the main one. */
  onClosePane?: () => void;
  /** What a page built on this conversation (a work group) adds to its standard header. */
  head?: HeaderExtras;
  top?: ReactNode;
  bottom?: ReactNode;
  side?: ReactNode;
  /** What the side slot's drawer calls itself when the rail does not fit. */
  sideLabel?: string;
  rounds?: RoundMark[];
}) {
  // A long conversation opens on its last turns; the earlier ones come as it is scrolled up.
  const { transcript, error, reload, loadEarlier: fetchEarlier } = useSession(name, { page: HISTORY_PAGE });
  const tree = useRunTree();
  const agents = useAgents();
  const members = useWorkGroupMembers();
  const [cite, setCite] = useState<{ n: number; text: string }>();
  const agentId = transcript?.agent.id;
  const ledRuns = useRunsLedBy(agentId);
  // The conversation's one team (its Work's): shown in the side by every conversation that has
  // one, with or without rounds; a work group's page passes its round's side instead, which
  // carries the same panel.
  const teamIds = transcript?.team ?? [];
  const teamSide =
    transcript?.work_id && teamIds.length > 0 ? (
      <div className="ca-work-side">
        <TeamPanel workId={transcript.work_id} team={teamIds} repo={transcript.agent.cwd} lead={transcript.agent.id} agents={agents.data} resetKey={transcript.work_id} spend={transcript.conversation_cost_usd} />
      </div>
    ) : undefined;
  const side = sideProp ?? teamSide;
  const sideLabel = sideProp ? sideLabelProp : "团队";
  const execRunIdRef = useRef<string | undefined>(undefined);
  const execution = useHubData(
    () => (agentId ? api.agentExecution(agentId) : Promise.resolve(null)),
    [agentId],
    (e) => {
      if (!agentId) return false;
      switch (e.type) {
        case "agent.updated":
          return e.data.agent.id === agentId;
        case "agent.status_changed":
        case "agent.segment_started":
        case "agent.segment_ended":
          return e.data.id === agentId;
        case "task.status_changed":
          return e.data.assignee === agentId || e.data.run_id === execRunIdRef.current;
        case "task.handed_off":
          return e.data.handoff.from === agentId || e.data.handoff.to === agentId || e.data.run_id === execRunIdRef.current;
        case "run.status_changed":
          return e.data.id === execRunIdRef.current;
        default:
          return false;
      }
    },
  );
  execRunIdRef.current = execution.data?.execution?.run_id;
  const questions = useQuestions();
  const questionArea = useRef<HTMLDivElement>(null);
  const questionLookup = lookupQuestion({ id: questionId, items: questions.data?.items, loading: questions.loading, error: questions.error });
  // 「这条待办已经处理了」 stays on screen after the question id leaves the URL (see below).
  const [handledNote, setHandledNote] = useState(false);
  useEffect(() => setHandledNote(false), [name]);
  useEffect(() => {
    if (!questionId) return;
    if (questionLookup === "handled") {
      // Handled: the link's question id is no longer useful, so take it out of the URL.
      setHandledNote(true);
      replaceNavigate("s", name);
    } else if (questionLookup === "open") setHandledNote(false);
  }, [questionId, questionLookup, name]);
  useEffect(() => {
    if (!questionId || !questions.data) return;
    // The id is the item's own; the cards above this input are only this agent's (QuestionCards `from`).
    const index = questionsFrom(pending(questions.data.items), agentId).findIndex((item) => item.id === questionId);
    if (index < 0) return;
    const area = questionArea.current;
    if (!area) return;
    let done = false;
    const locate = () => {
      if (done) return;
      const card = area.querySelectorAll<HTMLElement>(".asks > .ask")[index];
      if (!card) {
        // 3 is questions.tsx's FIT; update both if its visible-card limit changes.
        if (index >= 3) area.querySelector<HTMLButtonElement>(".tools-more")?.click();
        return;
      }
      done = true;
      card.id = `human-item-${questionId}`;
      card.scrollIntoView({ block: "nearest" });
      const input = card.querySelector<HTMLElement>("input, textarea");
      const touch = isTouchPrimary();
      if (touch || !input) card.tabIndex = -1;
      (touch ? card : input ?? card).focus();
    };
    const observer = new MutationObserver(locate);
    observer.observe(area, { childList: true, subtree: true });
    locate();
    return () => observer.disconnect();
  }, [questionId, questions.data, agentId]);
  const outgoing = useOutbox(agentId, transcript?.turns);
  const { hidden: railOff } = useRail();
  // The run's side slot: a rail beside the conversation while it has room, else a drawer the
  // header opens. The plain info rail needs more room, since nothing waits on it.
  const [drawer, setDrawer] = useState(false);
  const [width, setWidth] = useState(0);
  const paneRef = useRef<HTMLElement | null>(null);
  const ro = useRef<ResizeObserver | null>(null);
  // A callback ref: the section mounts once the transcript has loaded.
  const measure = useCallback((el: HTMLElement | null) => {
    paneRef.current = el;
    ro.current?.disconnect();
    if (!el) return;
    setWidth(el.clientWidth);
    ro.current = new ResizeObserver(() => setWidth(el.clientWidth));
    ro.current.observe(el);
  }, []);

  useEffect(() => (agentId ? view(agentId) : undefined), [agentId]);

  const sidebar = useSidebar();
  const narrow = useIsNarrow();
  const { state: panesState } = useLayout();
  const floatTools = usePlatform().layout !== "wide";
  const toolsOpen = panesState.docks.right.open && !floatTools;
  // Wide enough for a rail again, and the outer tool column is not already docked beside us:
  // never show two right columns at the same time.
  const rail = !railOff && !toolsOpen && width >= (side ? SIDE_ROOM : RAIL_ROOM);
  const sideResize = useRunSideResize(paneRef, rail && Boolean(side));
  useEffect(() => {
    if (rail) setDrawer(false);
  }, [rail]);

  // A drawer that no longer has to be one (the window widened) is not a drawer left open.
  const drawerRef = useRef<HTMLElement | null>(null);
  const drawerOpen = !rail && Boolean(side) && drawer;
  useBackHandler(drawerOpen, () => setDrawer(false));
  useEffect(() => {
    if (!drawer) return;
    drawerRef.current?.focus();
    const close = () => setDrawer(false);
    const onKey = (e: globalThis.KeyboardEvent) => {
      if (e.key === "Escape") close();
    };
    window.addEventListener("keydown", onKey);
    // Opening a task in the tool column replaces the drawer: it has served its purpose.
    window.addEventListener("hashchange", close);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("hashchange", close);
    };
  }, [drawer]);

  if (!transcript) {
    const gone = !!error && /not found/i.test(error);
    const cachedAgent = agents.data?.find((a) => a.id === name || a.name.toLowerCase() === name.toLowerCase());
    return (
      <section className="pane">
        {/* A work group's title does not wait for the lead's conversation. */}
        <div className="topbar">
          <NarrowBackButton />
          <span className="title">{head?.loadingTitle ?? (cachedAgent ? conversationName(cachedAgent, members) : "加载中…")}</span>
        </div>
        <div className="page-inner">
          {gone ? (
            <div className="empty">
              <h1>这个对话已经不在了</h1>
              {onClose && <button onClick={onClose}>关闭这一栏</button>}
            </div>
          ) : error ? (
            <>
              <ErrorBox error={error} />
              <button type="button" className="ghost small" style={{ marginTop: 10 }} onClick={reload}>
                重试
              </button>
            </>
          ) : (
            <p className="muted">加载中…</p>
          )}
        </div>
      </section>
    );
  }
  const { agent, capabilities, turns, usage } = transcript;
  const runs = tree.data ?? [];
  const everyone = agents.data ?? [];
  // A plan waits in the lead's own conversation and in the chat that started the Work: the
  // person said 开始 there, so that is where they pick who runs each task (AGENT-WORKSPACE §6.1).
  // A run the policy approves on its own never gets a card, even while a stale
  // `awaiting_approval` status is still on record (lib/policy.ts planWaitsForPerson).
  const pendingPlans = runs.filter(
    (d) => (d.run.planner === agent.id || d.run.origin_chat_id === agent.id) && d.run.status === "awaiting_approval" && planWaitsForPerson(d.run),
  );
  const liveRuns = runs.filter((d) => d.run.planner === agent.id && ACTIVE_RUN.includes(d.run.status) && d.run.status !== "awaiting_approval");
  // First iteration: recent runs plus all runs led by this agent. Older assigned tasks may be
  // absent; fetching every run's detail for every session and event would be too expensive.
  const associated = [...new Map([...runs, ...(ledRuns.data ?? [])].map((d) => [d.run.id, d])).values()];
  const tasks = associated.flatMap((d) => d.tasks.filter((t) => t.assignee === agent.id || t.reviewer === agent.id).map((t) => ({ run: d.run, task: t })));
  // A teammate's tasks are segments of its own conversation, each marked where it began.
  const segments = segmentsOf(agent.id, associated);
  const queued = turns.filter(inNextUp);
  const poisoned = moderationTurn(turns, agent.status, transcript.error);
  const led = ledRuns.data ?? [];
  const recruits = teamIds.flatMap((id) => everyone.filter((a) => a.id === id && !a.archived_at));
  // The turn running now, and (when it works a task for a run) that task's counts: both are on
  // the live line under the turn, the one place it is shown.
  const runningTurn = turns.findLast((turn) => !!turn.started_at && !turn.completed_at);
  const workingTask = tasks
    .filter(({ task }) => taskState(task).bucket === "active")
    .sort((a, b) => rankTask(a.task.status) - rankTask(b.task.status) || b.task.updated_at.localeCompare(a.task.updated_at))[0];
  const live: LiveTurn | undefined = runningTurn
    ? {
        agentId: agent.id,
        since: Date.parse(runningTurn.started_at!),
        ...(runningTurn.last_output_at ? { lastOutputAt: Date.parse(runningTurn.last_output_at) } : {}),
        items: runningTurn.items,
        ...(workingTask ? { task: workingTask.task, siblings: runs.find((d) => d.run.id === workingTask.run.id)?.tasks } : {}),
      }
    : undefined;
  const activeLedRun = !head
    ? (runs.find((d) => d.run.planner === agent.id && isRunActive(d.run.status))?.run ??
      led.find((d) => isRunActive(d.run.status))?.run)
    : undefined;
  // Who @ offers: this conversation's recruits, then the other agents working in its project.
  const mates = [
    ...recruits,
    ...(isChat(agent) ? [] : everyone.filter((a) => a.id !== agent.id && !a.archived_at && !recruits.includes(a) && wsKey(homeOf(a)) === wsKey(homeOf(agent)))),
  ];

  const citeText = (raw: string) => {
    const quoted = raw
      .trim()
      .split(/\r?\n/)
      .map((l) => `> ${l}`)
      .join("\n");
    if (!quoted) return;
    setCite((prev) => ({ n: (prev?.n ?? 0) + 1, text: quoted }));
  };

  return (
    <CiteContext.Provider value={agent.archived_at ? undefined : citeText}>
    <SideSlot.Provider value={{ narrow: !rail, open: drawer, toggle: () => setDrawer((d) => !d), canShowRail: railOff && !toolsOpen && width >= (side ? SIDE_ROOM : RAIL_ROOM), railLabel: side ? sideLabel : "信息栏" }}>
      <section className={`pane ca-chat ${rail ? "with-rail" : ""} ${side ? "run-side ca-work-pane" : ""}`} ref={measure} onPointerDownCapture={() => focusSession(name)} onFocusCapture={() => focusSession(name)}>
        <Header
          agent={agent}
          capabilities={capabilities}
          usage={usage}
          driver={transcript.driver}
          execution={execution.data?.execution}
          reloadExecution={execution.reload}
          stopRun={activeLedRun}
          extras={head}
          onClose={onClose ?? onClosePane}
        />
        {head?.below}
        {/* A phone: one screen, one question; the folded list goes. */}
        {!narrow && <WorkContext led={led} execution={execution.data?.execution} />}
        <NoticeBar agent={agent} />
        <LiveInfo.Provider value={live}>
        <Conversation key={agent.id} agent={agent} turns={turns.filter(inConversation)} hasMore={!!transcript.has_more} olderCount={Math.max(0, (transcript.total_turns ?? 0) - turns.length)} fetchEarlier={fetchEarlier} switches={transcript.switches ?? []} handoffs={handoffsOf(ledRuns.data ?? [])} works={workDecisions(questions.data?.items ?? [], agent.id)} agents={everyone} tree={runs} top={top} rounds={rounds} segments={segments} focusMessageId={focusMessageId} focusSegment={focusSegment}>
          {outgoing.map((m) => (
            <Sending key={m.key} message={m} agent={agent} />
          ))}
          {bottom}
        </Conversation>
        </LiveInfo.Provider>
        {rail && side && (
          <aside className="rail rail-run" aria-label={sideLabel}>
            <ResizeBar onPointerDown={sideResize.onPointerDown} onDoubleClick={sideResize.onDoubleClick} />
            {side}
          </aside>
        )}
        {rail && !side && <InfoRail agent={agent} usage={usage} turns={turns} tasks={tasks} led={led} agents={everyone} />}
        {/* No room beside the conversation: the same panels, over it, opened from the header. */}
        {!rail && side && drawer && (
          <>
            <div className="rail-scrim" onClick={() => setDrawer(false)} />
            <aside className="rail rail-run rail-drawer" role="dialog" aria-label={sideLabel} ref={drawerRef} tabIndex={-1}>
              <div className="rail-drawer-head">
                <strong>{sideLabel}</strong>
                <span className="spacer" />
                <button className="ghost icon" onClick={() => setDrawer(false)} aria-label="关闭面板" title="关闭面板">
                  <Icon name="close" size={14} />
                </button>
              </div>
              {side}
            </aside>
          </>
        )}
        <div className="dock">
          {/* One strip is enough: the pane beside leaves it to the main one. A run page passes its
              own strip (`top`), scoped to that run, so the dock's list would add every other run's
              「告诉你」. */}
          {!onClose && !side && <div className="dock-asks" ref={questionArea}><QuestionCards agents={everyone} from={agent.id} />{questionLookup === "failed" && <p role="alert" className="question-missing">没能读取待办：{questions.error}</p>}{questionLookup === "missing" && <p role="alert" className="question-missing">找不到这条待办：它可能已过期或已被删除。</p>}{handledNote && <p role="status" className="question-missing question-handled">这条待办已经处理了。</p>}</div>}
          {/* Who else waits on you is the list's and 待办's question; a phone's conversation keeps to its own. */}
          {!onClose && !sidebar.docked && !narrow && <NeedsYouStrip agents={everyone} tree={runs} />}
          {!side && <RunStrip runs={liveRuns} agents={everyone} />}
          <QueuePanel agent={agent} agents={everyone} queued={queued} delivery={transcript.delivery} compact={narrow} />
          {agent.status === "error" && transcript.error && !isModerationError(transcript.error) && (
            <div className="error-bar" role="alert" title={transcript.error}>
              <strong>{errorHint(transcript.error, transcript.exit)}</strong>
              <span className="mono small">{transcript.error}</span>
            </div>
          )}
          {poisoned && !agent.archived_at && (
            <SessionModeration
              agent={agent}
              turn={poisoned}
              onCarryOn={() => paneRef.current?.querySelector<HTMLTextAreaElement>(".dock .composer textarea")?.focus()}
            />
          )}
          {agent.archived_at ? (
            <div className="archived-bar">
              <Icon name="archive" size={14} />
              <span>这个对话已归档，它的团队也一起停下了。恢复后可以继续。</span>
              <button onClick={() => void api.archiveAgent(agent.id, false)}>恢复对话</button>
            </div>
          ) : (
            <Composer agent={agent} capabilities={capabilities} driver={transcript.driver} delivery={transcript.delivery} cite={cite} plans={pendingPlans} onPlanDone={reload} mates={mates} />
          )}
        </div>
      </section>
    </SideSlot.Provider>
    </CiteContext.Provider>
  );
}

type Execution = Awaited<ReturnType<typeof api.agentExecution>>["execution"];

function WorkContext({ led, execution: x }: { led: RunDetail[]; execution?: Execution }) {
  // Only the lead's note: a teammate's tasks are segments of its own conversation, marked in it.
  const lead = led.find(({ run }) => run.id === x?.run_id);
  if (!lead?.run.lead_note) return null;
  return <div className="session-work-context">
    <span>{lead.run.lead_note}</span>
  </div>;
}

/**
 * What the session lost on the way back (src/notices.ts), in the hub's words: kept at the top
 * until the person closes each one, rather than folded under an old message.
 */
function NoticeBar({ agent }: { agent: Agent }) {
  const notices = useNotices(agent.id);
  if (!notices.length) return null;
  return (
    <div className="notice-bar" role="alert">
      {notices.map((n) => (
        <div key={n.id} className="notice-row">
          <span className="notice-text">{n.message}</span>
          <span className="notice-at">{clock(n.at)}</span>
          <button className="ghost icon" onClick={() => dismissNotice(agent.id, n.id)} title="知道了，关掉这条提示" aria-label="关掉这条提示">
            <Icon name="close" size={13} />
          </button>
        </div>
      ))}
    </div>
  );
}

/**
 * The command that carries this session on in its own CLI, in a terminal, by the same
 * session id. The hub writes it; when it cannot be done, the copy
 * button is off and the hub's reason is shown.
 */
function ResumePanel({ agent, onClose }: { agent: Agent; onClose: () => void }) {
  const now = useHubData(
    () => api.resumeCommand(agent.id),
    [agent.id],
    (e) => (e.type === "agent.updated" && e.data.agent.id === agent.id) || (e.type === "agent.status_changed" && e.data.id === agent.id),
  );
  const [copied, setCopied] = useState(false);
  const r = now.data;
  async function copy() {
    if (!r?.command) return;
    try {
      await writeClipboard(r.command);
      setCopied(true);
      setTimeout(() => setCopied(false), 1500);
    } catch {
      // The command is shown; it can be copied by hand.
    }
  }
  return (
    <div className="resume-pop">
      <div className="resume-head">
        <strong>在终端里接着聊</strong>
        <span className="muted small">用同一个 session id 恢复原生 CLI 会话{r?.shell === "powershell" ? "，PowerShell 写法" : ""}</span>
        <span className="spacer" />
        <button className="ghost icon" onClick={onClose} title="收起" aria-label="收起">
          <Icon name="close" size={14} />
        </button>
      </div>
      {now.error && <ErrorBox error={now.error} />}
      {!r ? (
        !now.error && <p className="muted small">读取中…</p>
      ) : (
        <>
          {r.command ? <pre className="resume-command">{r.command}</pre> : <p className="resume-why">{r.unavailable}</p>}
          <div className="resume-actions">
            <button className="small" disabled={!r.command} onClick={() => void copy()} title={r.unavailable ?? "复制到剪贴板，粘贴到终端运行"}>
              <span className="row" style={{ gap: 5 }}>
                <Icon name={copied ? "check" : "copy"} size={13} />
                {copied ? "已复制" : "复制原生恢复命令"}
              </span>
            </button>
            {r.session_id && <span className="muted small mono">session {r.session_id}</span>}
          </div>
          {r.command && r.env.length > 0 && (
            <p className="muted small">
              带上的环境：{r.env.map((e) => e.name).join("、")}。只有账号配置目录和代理，不含令牌。
            </p>
          )}
          {r.notes.map((n) => (
            <p key={n} className="resume-note">
              {n}
            </p>
          ))}
        </>
      )}
    </div>
  );
}


/** One item a page adds to the header's ⋯, after the conversation's own. */
export type HeaderMenuItem = { key: string; label: string; sub?: string; icon?: IconName; danger?: boolean; onPick: () => void };

/**
 * What a page built on a conversation (a work group) adds to the
 * conversation's own header, instead of replacing it: the lead's name, model and context ring
 * stay.
 */
export type HeaderExtras = {
  /** Takes the title's place (the group's name, click to rename); the agent's name moves under it. */
  title?: ReactNode;
  /** What the header says before the conversation has loaded. */
  loadingTitle?: string;
  /** The page's state word (在做 / 等你 / 失败), shown before the agent's own. */
  state?: { word: string; tone: string; detail?: string };
  /** The pin's key (pinKey.work); the conversation's own otherwise. */
  pin?: string;
  /** Optional explicit topbar actions (such as 1-click stop project run). */
  actions?: ReactNode;
  menu?: HeaderMenuItem[];
  /** Under the header: a toast. */
  below?: ReactNode;
  /** Where the side does not fit (a phone): under the title, in place of who and which model. */
  sub?: ReactNode;
};

/**
 * The conversation's header: its title, who and which
 * model, one state word while it works or failed (nothing while idle), and on the right the
 * context ring, 置顶 and ⋯. Everything else lives in ⋯ or the rail. A session working a task
 * says 在做 #key / 检查 #key as its state word, linked to the task; 中断任务 #key is in ⋯.
 * A Leader says nothing extra: its work group's page is the round.
 */
function Header({
  agent,
  capabilities,
  usage,
  driver,
  execution: x,
  reloadExecution,
  stopRun,
  extras,
  onClose,
}: {
  agent: Agent;
  capabilities: Capabilities | null;
  usage: TranscriptUsage | null;
  driver: string | null;
  execution?: Execution;
  reloadExecution: () => void;
  stopRun?: Run;
  extras?: HeaderExtras;
  onClose?: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const [profile, setProfile] = useState(false);
  const [resume, setResume] = useState(false);
  const stop = useArmed();
  const nodes = useNodes();
  const pin = extras?.pin ?? pinKey.session(agent.id);
  const { toggles, items: view } = useViewItems(pin);
  const own = agentStateWord(agent.status);
  const state = extras?.state ?? own;
  // What the hub says the agent is doing now wins; the execution's own role is the fallback.
  const kind = relationKind(agent);
  const leading = kind ? kind === "lead" : x?.role === "lead";
  const reviewing = kind ? kind === "reviewing" : x?.role === "reviewer";
  const task = x && !leading && x.task_id && x.task_key ? { id: x.task_id, key: x.task_key, run: x.run_id } : undefined;
  const remoteNode = isRemoteNodeId(agent.node)
    ? nodes.data?.find((n) => !n.local && (n.id === agent.node || n.name === agent.node))
    : undefined;
  const external = agent.plugin === "external";
  // The topic is the conversation's title when it has one; the agent's name then moves under it.
  // A one-person conversation shows no name at all: its title is its topic, else 「新对话」.
  const titled = !!extras?.title;
  const named = goesByName(agent, useWorkGroupMembers());
  const topic = titled ? undefined : agent.topic?.trim() || (named ? undefined : "新对话");
  const model = agentModel(agent);
  const sub = useSideSlot().narrow ? extras?.sub : undefined;
  // A work group's page (or a run's) is the group, not the Leader: the Leader's own doors
  // (名片, 终端恢复, 提交图) stay on its own conversation page.
  const group = titled;

  async function run(action: () => Promise<unknown>) {
    setBusy(true);
    setError(undefined);
    try {
      await action();
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      <div className="topbar ca-chat-head">
        <NarrowBackButton label="返回对话列表" />
        <span className="who-block ca-chat-titles">
          {titled ? (
            extras!.title
          ) : topic ? (
            <span className="title ca-chat-title" title={topic}>
              {topic}
            </span>
          ) : (
            <AgentName agent={agent} />
          )}
          {sub ?? (
            <span
              className={`ca-chat-who ${group ? "ca-chat-who-link" : ""}`}
              title={group ? "这是和 Leader 的对话，放在团队里看；点一下打开它自己的会话页" : driver ? `${vendorName(agent.plugin)}，driver ${driver}` : undefined}
              {...(group ? { role: "link", tabIndex: 0, onClick: () => navigate("s", agent.name), onKeyDown: (e: ReactKeyboardEvent) => { if (e.key === "Enter") navigate("s", agent.name); } } : {})}
            >
              {(topic || titled) && named && <AgentName agent={agent} small />}
              {model && (
                <span className={(topic || titled) && named ? "ca-chat-model" : undefined}>
                  {(topic || titled) && named ? "，" : ""}
                  {model}
                </span>
              )}
            </span>
          )}
        </span>
        {task ? (
          <a className="v3-st act" role="status" href={`#/runs/${task.run}/tasks/${task.id}`} title={`正在${reviewing ? "检查" : "做"}任务 #${task.key}，你的消息会排在后面`}>
            {reviewing ? "检查" : "在做"} #{task.key}
          </a>
        ) : (
          state && (
            <span className={`v3-st ${state.tone}`} role="status" title={"detail" in state ? state.detail : undefined}>
              {state.word}
            </span>
          )
        )}
        {isRemoteNodeId(agent.node) && (
          <a
            href="#/settings/devices"
            className={`chip node-chip hide-narrow ${remoteNode && !remoteNode.online ? "dim" : ""}`}
            title={
              remoteNode
                ? `运行在节点 ${remoteNode.name}（${remoteNode.hostname}，${remoteNode.online ? "在线" : "离线"}）`
                : `运行在远程节点 ${agent.node}`
            }
          >
            <OsIcon os={normalizeNodeOs(remoteNode?.os)} size={12} />
            <span>{remoteNode?.name ?? agent.node}</span>
            <span className={`dot ${remoteNode?.online ? "ok" : "off"}`} aria-hidden="true" />
          </a>
        )}
        <div className="spacer" />
        {extras?.actions ?? (stopRun && <StopRunButton run={stopRun} compact onError={setError} />)}
        <ContextUsageButton agent={agent} usage={usage} variant="topbar" />
        {toggles.map((t) => (
          <button key={t.key} type="button" className={`v3-ib view-toggle ${t.on ? "on" : ""}`} onClick={t.onPick} title={t.tip} aria-pressed={t.on}>
            <Icon name={t.icon} size={16} />
          </button>
        ))}
        <MoreMenu
          view={view}
          busy={busy}
          stopArmed={stop.armed}
          resume={resume}
          interrupt={agent.status === "running" && capabilities?.interrupt !== false ? () => run(() => api.cancelAgent(agent.id)) : undefined}
          interruptTask={task ? { key: task.key, onPick: () => void run(() => api.interruptExecution(agent.id)).then(reloadExecution) } : undefined}
          extra={extras?.menu}
          stop={agent.status !== "stopped" ? (close) => stop.click(() => { close(); void run(() => api.stopAgent(agent.id)); }) : undefined}
          toggleResume={() => setResume(!resume)}
          graph={!external && !group ? () => openTool("graph", { agent: agent.name }) : undefined}
          profile={!external && !group ? () => setProfile(!profile) : undefined}
          noResume={group}
        />
        {onClose && (
          <button className="v3-ib split-close" onClick={onClose} title="关闭这一栏" aria-label="关闭这一栏">
            <Icon name="close" size={15} />
          </button>
        )}
      </div>
      {profile && <ProfileDialog agent={agent} onClose={() => setProfile(false)} />}
      {resume && <ResumePanel agent={agent} onClose={() => setResume(false)} />}
      {error && (
        <div style={{ padding: "8px 20px 0" }}>
          <ErrorBox error={error} />
        </div>
      )}
    </>
  );
}

/** 名片: a small dialog over the page (a bottom sheet on a phone); Esc or a click outside closes it. */
function ProfileDialog({ agent, onClose }: { agent: Agent; onClose: () => void }) {
  const [editing, setEditing] = useState(false);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        onClose();
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [onClose]);
  useBackHandler(true, onClose);
  return (
    <div className="profile-scrim" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className={`profile-pop ${editing ? "editing" : "card-view"}`} role="dialog" aria-modal="true" aria-label="名片">
        {editing ? <ProfileEditor agent={agent} onDone={onClose} /> : <ProfileCard agent={agent} dir={homeOf(agent)} onEdit={() => setEditing(true)} onClose={onClose} />}
      </div>
    </div>
  );
}

/**
 * The header's less frequent actions, behind one `⋯` so the name keeps its room on any width.
 * 中断本轮 and 停止进程 are not the same thing, and each item says how (runtime.rs `cancel` /
 * `stop`): the first interrupts the running turn only — the process, its context and the
 * messages waiting behind it stay; the second ends the process and withdraws what still waits,
 * and the next message starts it again. Stopping asks for a second click, like before.
 */
function MoreMenu({
  view,
  busy,
  stopArmed,
  resume,
  interrupt,
  interruptTask,
  stop,
  toggleResume,
  graph,
  profile,
  noResume,
  extra,
}: {
  /** The view switches and 置顶, first: what used to be loose icons in the header. */
  view: HeaderMenuItem[];
  noResume?: boolean;
  busy: boolean;
  stopArmed: boolean;
  resume: boolean;
  interrupt?: () => void;
  /** Takes the session off the task it works for a run; the Leader then hands the task on. */
  interruptTask?: { key: string; onPick: () => void };
  extra?: HeaderMenuItem[];
  /** Called with `close`, which the second (confirming) click uses. */
  stop?: (close: () => void) => void;
  toggleResume: () => void;
  graph?: () => void;
  profile?: () => void;
}) {
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLSpanElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const close = useCallback((focus = true) => {
    setOpen(false);
    if (focus) button.current?.focus();
  }, []);
  useBackHandler(open, () => close(false));
  useEffect(() => {
    if (!open) return;
    // The first item takes focus, so the menu is usable from the keyboard at once.
    ref.current?.querySelector<HTMLButtonElement>('[role="menuitem"]:not(:disabled)')?.focus();
    const away = (e: MouseEvent) => {
      if (!ref.current?.contains(e.target as Node)) close(false);
    };
    window.addEventListener("mousedown", away);
    return () => window.removeEventListener("mousedown", away);
  }, [open, close]);
  function onKey(e: ReactKeyboardEvent) {
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      close();
      return;
    }
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp" && e.key !== "Home" && e.key !== "End") return;
    const items = [...(ref.current?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]:not(:disabled)') ?? [])];
    if (!items.length) return;
    e.preventDefault();
    const at = items.indexOf(document.activeElement as HTMLButtonElement);
    const next = e.key === "Home" ? 0 : e.key === "End" ? items.length - 1 : (at + (e.key === "ArrowDown" ? 1 : -1) + items.length) % items.length;
    items[next].focus();
  }
  const pick = (action: () => void) => () => {
    close();
    action();
  };
  return (
    <span className="more-anchor" ref={ref} onKeyDown={open ? onKey : undefined}>
      <button
        ref={button}
        className={`v3-ib more-toggle ${open ? "on" : ""}`}
        onClick={() => setOpen(!open)}
        title="更多"
        aria-label="更多操作"
        aria-haspopup="menu"
        aria-expanded={open}
      >
        <Ellipsis size={16} strokeWidth={1.75} absoluteStrokeWidth aria-hidden="true" className="icon" />
      </button>
      {open && (
        <div className="more-menu" role="menu" aria-label="更多操作">
          {view.map((item) => (
            <MoreItem key={item.key} icon={item.icon ? <Icon name={item.icon} size={13} /> : undefined} label={item.label} tip={item.sub} onClick={pick(item.onPick)} />
          ))}
          {view.length > 0 && <div className="more-sep" role="separator" />}
          {interrupt && <MoreItem icon={<Icon name="stop" size={13} />} label={<>中断本轮 <kbd>Esc</kbd></>} tip="停下正在跑的这一轮；进程、上下文和排队的消息都留着" disabled={busy} onClick={pick(interrupt)} />}
          {stop && (
            <MoreItem
              icon={<Icon name="close" size={13} />}
              className={stopArmed ? "danger armed" : undefined}
              label={stopArmed ? "再点一次，停止进程" : "停止进程…"}
              tip="结束 agent 进程，撤回还在排队的消息；下次发消息会重新启动"
              disabled={busy}
              onClick={() => stop(() => close())}
            />
          )}
          {interruptTask && <MoreItem icon={<Icon name="stop" size={13} />} label={`中断任务 #${interruptTask.key}`} tip="这次执行记为被你打断，会话回到项目里，Leader 收到通知后改派" disabled={busy} onClick={pick(interruptTask.onPick)} />}
          {(interrupt || interruptTask || stop) && <div className="more-sep" role="separator" />}
          {extra?.map((item) => (
            <MoreItem key={item.key} icon={item.icon ? <Icon name={item.icon} size={13} /> : undefined} className={item.danger ? "danger" : undefined} label={item.label} tip={item.sub} onClick={pick(item.onPick)} />
          ))}
          {!!extra?.length && <div className="more-sep" role="separator" />}
          {!noResume && <MoreItem icon={<Icon name="terminal" size={13} />} label={resume ? "收起终端恢复" : "终端恢复"} tip="复制原生恢复命令，在终端里用同一个 session id 接着聊" onClick={pick(toggleResume)} />}
          {profile && <MoreItem item="profile" icon={<Icon name="account" size={13} />} label="名片" tip="名字、头像和模型" onClick={pick(profile)} />}
          {graph && <MoreItem icon={<Icon name="branch" size={13} />} label="提交图" tip="在右侧工具列看这个会话检出的提交：HEAD 和本地分支" onClick={pick(graph)} />}
        </div>
      )}
    </span>
  );
}

/**
 * One row of the header's ⋯: an icon and a short label; what it does in more words is its
 * hover tip (the page's TitleTipLayer), not a second line.
 */
function MoreItem({ item, icon, label, tip, className, disabled, onClick }: { item?: string; icon?: ReactNode; label: ReactNode; tip?: string; className?: string; disabled?: boolean; onClick: () => void }) {
  return (
    <button role="menuitem" data-item={item} className={className} disabled={disabled} title={tip} onClick={onClick}>
      {icon ?? <span className="icon more-icon-gap" aria-hidden="true" />}
      <span className="more-text">
        <span>{label}</span>
      </span>
    </button>
  );
}

/**
 * The agent's name; click to rename. A name the hub made up says so, as an invitation to give
 * it one. The agent hears its new name with its next message.
 */
function AgentName({ agent, small = false }: { agent: Agent; small?: boolean }) {
  const [editing, setEditing] = useState(false);
  const [value, setValue] = useState(agent.name);
  const [error, setError] = useState<string>();
  async function save() {
    const name = value.trim();
    if (!name || name === agent.name) return setEditing(false);
    try {
      await api.renameAgent(agent.id, name);
      setEditing(false);
      setError(undefined);
    } catch (err) {
      setError(errorText(err));
    }
  }
  if (editing)
    return (
      <input
        className={`name-edit ${error ? "bad" : ""}`}
        autoFocus
        value={value}
        maxLength={32}
        title={error ?? "Enter 保存 · Esc 取消"}
        aria-label="新名字"
        onChange={(e) => setValue(e.target.value)}
        onBlur={() => void save()}
        onKeyDown={(e) => {
          if (e.key === "Enter" && !isImeEvent(e)) void save();
          if (e.key === "Escape" && !isImeEvent(e)) {
            setEditing(false);
            setError(undefined);
          }
        }}
      />
    );
  const generated = agent.name_source === "generated";
  return (
    <button
      className={small ? "ca-chat-name name-button" : "title name-button"}
      onClick={() => {
        setValue(agent.name);
        setEditing(true);
      }}
      title={generated ? "名字是自动起的，点一下改名" : "点一下改名"}
    >
      {agent.name}
    </button>
  );
}

/** A message sent from here, while the hub wakes the agent up and takes it (or why it did not). */
function Sending({ message, agent }: { message: Outgoing; agent: Agent }) {
  // The row's state changes in place (P0-1). "Waking" is about the process; whether the message
  // waits, and why, is the hub's own delivery state (P1-4) — an external agent is never woken.
  const delivery = useDelivery(agent.id);
  const speaker = useSpeakerName(agent);
  const state =
    message.steered ? "已插入本轮，等模型读取"
    : message.queued ? "排队"
    : delivery?.state === "held" ? `等 ${speaker} 自己来取`
    : delivery?.state === "starting" || agent.status === "stopped" || agent.status === "starting" || agent.status === "error" ? `正在唤起 ${speaker}…`
    : "发送中…";
  return (
    <div className="turn sending">
      <PersonMessage>
        {(message.text || !message.attachments?.length) && <div className="bubble">{message.text}</div>}
        {!!message.attachments?.length && <div className="turn-note small muted">附件：{message.attachments.map((a) => a.name).join("、")}</div>}
      </PersonMessage>
      {message.error ? (
        <div className="turn-note danger row" style={{ alignSelf: "flex-end", gap: 8 }} title={message.errorRaw ?? message.error}>
          <span>{message.outcomeUnknown ? message.error : `没发出去：${message.error}`}</span>
          <button className="ghost small" title="用同一条消息重试，hub 不会重复发送" onClick={() => retryMessage(message.key)}>
            重试
          </button>
          <button className="ghost small" onClick={() => dismissMessage(message.key)}>
            删除
          </button>
        </div>
      ) : (
        <div className="working">
          <span className="busy-dots" aria-hidden="true">
            <i />
            <i />
            <i />
          </span>
          <span className="muted small" title={message.queued ? reasonText(message.queued) : undefined}>{state}</span>
        </div>
      )}
    </div>
  );
}

/**
 * A person's message that has not started: it waits, and this row says why — no other panel
 * holds a copy of it (P0-1). "立即发送" promotes this very message (same id) instead of
 * withdrawing it and sending another (P1-5); a failure leaves it waiting.
 */
function WaitingTurn({ turn, agent }: { turn: TranscriptTurn; agent: Agent }) {
  const [error, setError] = useState<string>();
  const extras = turnExtras(turn);
  const act = (action: () => Promise<unknown>) => {
    setError(undefined);
    action().catch((err) => setError(errorText(err)));
  };
  return (
    <div className="turn-note row" style={{ alignSelf: "flex-end", gap: 8 }}>
      <span className="v3-st" title={extras.queued_reason ? reasonText(extras.queued_reason) : undefined}>排队</span>
      <button className="ghost small" title="打断当前这一轮，先发这条（还是同一条消息）" onClick={() => act(() => api.sendMessageNow(agent.id, turn.message_id))}>
        立即发送
      </button>
      <button className="ghost small" onClick={() => act(() => api.withdrawMessage(agent.id, turn.message_id))}>
        撤回
      </button>
      {error && <span className="danger small" title={error}>{error}</span>}
    </div>
  );
}

/**
 * The conversation's scroll box and whether it follows the bottom. A part that grows on its own
 * (the live line under a running turn, once its timer has something new to say) uses this, since
 * only the conversation itself is re-rendered when a transcript item arrives.
 */
/**
 * The running turn's extra facts (output speed, the task it works on) for its live line: the one
 * place a running turn is shown in the session, so nothing above the conversation repeats it.
 */
const LiveInfo = createContext<LiveTurn | undefined>(undefined);

const Follow = createContext<{ el: RefObject<HTMLDivElement | null>; stick: RefObject<boolean> } | null>(null);

const HISTORY_PAGE = 50;
const findTurn = (element: HTMLElement, id: string) =>
  element.querySelector<HTMLElement>(`[data-turn="${CSS.escape(id)}"]`);

function Conversation({
  agent,
  turns,
  switches,
  handoffs,
  works = [],
  agents,
  tree,
  top,
  rounds,
  segments,
  focusMessageId,
  focusSegment,
  hasMore = false,
  olderCount = 0,
  fetchEarlier,
  children,
}: {
  agent: Agent;
  turns: TranscriptTurn[];
  /** The hub has turns before the first of `turns` (a paged session): `fetchEarlier` brings them. */
  hasMore?: boolean;
  /** How many turns the hub has before the loaded ones. */
  olderCount?: number;
  fetchEarlier?: (all?: boolean) => Promise<TranscriptTurn[]>;
  switches: ModelSwitch[];
  /** The handoffs of the tasks in every run this agent leads. */
  handoffs: Handoff[];
  /** What became of the Work this conversation proposed. */
  works?: WorkDecision[];
  agents: Agent[];
  tree: RunDetail[];
  top?: ReactNode;
  /** A work group's rounds, marked where each began. */
  rounds?: RoundMark[];
  /** A teammate's tasks, marked where each segment began. */
  segments?: SegmentMark[];
  /** Cross-session search jump target: load earlier turns if needed and scroll/highlight it. */
  focusMessageId?: string;
  /** A task whose segment to bring into view. */
  focusSegment?: string;
  children?: ReactNode;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const stick = useRef(true);
  const [firstTurn, setFirstTurn] = useState<string>();
  const pendingScroll = useRef<{ id: string; offset?: number }>(null);
  const remembered = firstTurn ? turns.findIndex((turn) => turn.message_id === firstTurn) : -1;
  const first = remembered >= 0 ? remembered : Math.max(0, turns.length - HISTORY_PAGE);
  const visible = first ? turns.slice(first) : turns;
  const follow = useMemo(() => ({ el: ref, stick }), []);
  // The run page shows its lead's conversation inside the run's scope: paths there are the run's.
  const outerScope = useFileScope();
  const fileScope = useMemo(() => outerScope ?? { kind: "agent" as const, agent: agent.id }, [outerScope, agent.id]);
  // One mark per message from a person; recomputed only when those change.
  const asked = turns.filter(fromPerson);
  const key = asked.map((t) => t.message_id).join(",");
  const entries = useMemo<MapEntry[]>(() => asked.map((t) => ({ id: t.message_id, text: t.input })), [key]);
  const notes = [
    ...switches,
    ...handoffs,
    ...works,
    ...(rounds ?? []).map((round) => ({ ...round, round_id: round.id })),
    ...(segments ?? []).map((segment) => ({ ...segment, segment_id: `${segment.id}:${segment.role}` })),
  ];
  const named = goesByName(agent, useWorkGroupMembers());

  const [fetching, setFetching] = useState<"idle" | "loading" | "failed">("idle");
  const fetchingRef = useRef(false);

  /** `asked`: the person pressed the button (a failed fetch is retried only then, not on every scroll). */
  function loadEarlier(asked = false) {
    const el = ref.current;
    if (!el || pendingScroll.current || fetchingRef.current) return;
    if (first === 0) {
      if (hasMore && fetchEarlier && (asked || fetching !== "failed")) fetchOlder();
      return;
    }
    const id = turns[first].message_id;
    const anchor = findTurn(el, id);
    if (!anchor) return;
    stick.current = false;
    pendingScroll.current = { id, offset: anchor.getBoundingClientRect().top - el.getBoundingClientRect().top };
    setFirstTurn(turns[Math.max(0, first - HISTORY_PAGE)].message_id);
  }

  /** Every turn loaded is shown: ask the hub for the page before them, and keep the view where it was. */
  function fetchOlder() {
    const id = turns[0]?.message_id;
    if (!id || !fetchEarlier) return;
    fetchingRef.current = true;
    setFetching("loading");
    stick.current = false;
    fetchEarlier().then(
      (older) => {
        fetchingRef.current = false;
        setFetching("idle");
        const shown = older.find(inConversation);
        const el = ref.current;
        const anchor = el && findTurn(el, id);
        if (!shown || !el || !anchor) return;
        pendingScroll.current = { id, offset: anchor.getBoundingClientRect().top - el.getBoundingClientRect().top };
        setFirstTurn(shown.message_id);
      },
      () => {
        fetchingRef.current = false;
        setFetching("failed");
      },
    );
  }

  function jumpTo(id: string) {
    const el = ref.current;
    if (!el) return;
    stick.current = false;
    const target = findTurn(el, id);
    if (target) {
      target.scrollIntoView({ block: "start", behavior: "smooth" });
      target.classList.remove("turn-flash");
      void target.offsetWidth;
      target.classList.add("turn-flash");
      return;
    }
    const index = turns.findIndex((turn) => turn.message_id === id);
    if (index < 0) return;
    pendingScroll.current = { id };
    setFirstTurn(turns[Math.max(0, index - 10)].message_id);
  }

  const jumpedRef = useRef<string | undefined>(undefined);
  const askedAllFor = useRef<string | undefined>(undefined);
  useEffect(() => {
    if (!focusMessageId || jumpedRef.current === focusMessageId) return;
    if (!turns.some((t) => t.message_id === focusMessageId)) {
      // A search result older than the loaded pages: bring the rest of the conversation once.
      if (hasMore && fetchEarlier && askedAllFor.current !== focusMessageId) {
        askedAllFor.current = focusMessageId;
        void fetchEarlier(true).catch(() => {});
      }
      return;
    }
    jumpedRef.current = focusMessageId;
    jumpTo(focusMessageId);
  }, [focusMessageId, turns]);

  // A segment picked in the work group's side: its separator, loading back to it when needed.
  const segmentDone = useRef<string | undefined>(undefined);
  useEffect(() => {
    const mark = focusSegment ? segments?.find((m) => m.id === focusSegment) : undefined;
    if (!mark || segmentDone.current === focusSegment) return;
    const el = ref.current?.querySelector<HTMLElement>(`[data-segment="${CSS.escape(mark.id)}"]`);
    if (el) {
      segmentDone.current = focusSegment;
      stick.current = false;
      el.scrollIntoView({ block: "start" });
      el.classList.remove("turn-flash");
      void el.offsetWidth;
      el.classList.add("turn-flash");
      return;
    }
    if (hasMore && fetchEarlier && (!turns.length || turns[0].sent_at > mark.at)) {
      if (askedAllFor.current !== `segment:${mark.id}`) {
        askedAllFor.current = `segment:${mark.id}`;
        void fetchEarlier(true).catch(() => {});
      }
      return;
    }
    const index = turns.findIndex((t) => t.sent_at >= mark.at);
    if (index >= 0 && index < first) setFirstTurn(turns[Math.max(0, index - 1)].message_id);
  }, [focusSegment, segments, turns, first]);

  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const pending = pendingScroll.current;
    if (pending) {
      pendingScroll.current = null;
      const target = findTurn(el, pending.id);
      if (!target) return;
      if (pending.offset === undefined) {
        target.scrollIntoView({ block: "start" });
        target.classList.remove("turn-flash");
        void target.offsetWidth;
        target.classList.add("turn-flash");
      } else el.scrollTop += target.getBoundingClientRect().top - el.getBoundingClientRect().top - pending.offset;
    } else if (stick.current && el.scrollHeight - el.scrollTop - el.clientHeight >= 1) {
      el.scrollTop = el.scrollHeight;
    }
  });

  return (
    <div className="convo-wrap">
      <div
        className="convo"
        ref={ref}
        onScroll={(e) => {
          const el = e.currentTarget;
          stick.current = el.scrollHeight - el.scrollTop - el.clientHeight < 60;
          if (!stick.current && el.scrollTop < 24) loadEarlier();
        }}
      >
        <div className="convo-inner">
          {top}
          {(first > 0 || hasMore) && (
            <button type="button" className="ghost small conversation-earlier" onClick={() => loadEarlier(true)} disabled={fetching === "loading"}>
              {fetching === "loading"
                ? "正在加载更早的消息…"
                : fetching === "failed"
                  ? "没能加载更早的消息，点这里重试"
                  : `加载更早的消息（还有 ${first + olderCount} 回合）`}
            </button>
          )}
          {turns.length === 0 && !top && (
            <div className="empty">
              <h1>{named ? `和 ${displayName(agent)} 开始对话` : chatTitleOf(agent)}</h1>
              <p>
                <code title={agent.model ? `${agent.plugin}/${agent.model}` : agent.plugin}>{agent.cwd}</code>
              </p>
            </div>
          )}
          <FileScopeProvider value={fileScope}>
          <AgentImageContext.Provider value={agent.id}>
          <CwdContext.Provider value={agent.cwd}>
          <Follow.Provider value={follow}>
            {byTime(visible, first ? notes.filter((note) => note.at >= visible[0].sent_at) : notes).map((x) =>
              "message_id" in x ? (
                <Turn key={x.message_id} turn={x} agent={agent} agents={agents} tree={tree} />
              ) : "round_id" in x ? (
                <RoundDivider key={x.round_id} round={x} />
              ) : "segment_id" in x ? (
                <SegmentDivider key={x.segment_id} segment={x} />
              ) : "task_key" in x ? (
                <HandoffLine key={x.id} handoff={x} agents={agents} />
              ) : "run_id" in x ? (
                <WorkNote key={x.id} work={x} />
              ) : (
                <SwitchNote key={x.at} change={x} />
              ),
            )}
          </Follow.Provider>
          </CwdContext.Provider>
          </AgentImageContext.Provider>
          </FileScopeProvider>
          {children}
        </div>
      </div>
      <ScrollThumb scroller={ref} />
      <TurnMap scroller={ref} entries={entries} onJump={jumpTo} />
    </div>
  );
}

/** Every handoff of the tasks in `runs` (the ones a lead leads): orchestration lines in its conversation. */
function handoffsOf(runs: RunDetail[]): Handoff[] {
  return runs.flatMap((d) => d.tasks.flatMap((t) => t.handoffs));
}

/**
 * Turns, model switches and handoffs in the order they happened (a switch before the message
 * it applies to; a handoff after the turn that caused it).
 */
function byTime(turns: TranscriptTurn[], notes: Note[]): (TranscriptTurn | Note)[] {
  const sorted = notes.slice().sort((a, b) => a.at.localeCompare(b.at));
  const out: (TranscriptTurn | Note)[] = [];
  let i = 0;
  for (const turn of turns) {
    while (i < sorted.length && sorted[i].at <= turn.sent_at) out.push(sorted[i++]);
    out.push(turn);
  }
  return out.concat(sorted.slice(i));
}

type Note = ModelSwitch | Handoff | WorkDecision | (RoundMark & { round_id: string }) | (SegmentMark & { segment_id: string });

/**
 * A separator in a conversation: where a round of the work group began (第 N 轮), or where a
 * teammate took a task (#key). Its label, title, state word and time, between two rules; `anchor`
 * is what a link to it scrolls to.
 */
function MarkDivider({ anchor, label, href, title, state, at, tip }: { anchor: { id: string; data: Record<string, string> }; label: string; href?: string; title: string; state: { glyph: string; word: string; tone: string; detail?: string }; at: string; tip?: string }) {
  return (
    <div className="round-note" id={anchor.id} {...anchor.data} role="separator" aria-label={`${label} ${title}，${state.word}`}>
      <span className="round-rule" aria-hidden="true" />
      {href ? (
        <a className="round-label" href={href} title={tip}>
          {label}
        </a>
      ) : (
        <span className="round-label" title={tip}>
          {label}
        </span>
      )}
      <span className="round-title" title={title}>
        {title}
      </span>
      <span className={`round-state ${state.tone}`} title={state.detail}>
        <span aria-hidden="true">{state.glyph}</span> {state.word}
      </span>
      <span className="round-at" title={time(at)}>
        {clock(at)}
      </span>
      <span className="round-rule" aria-hidden="true" />
    </div>
  );
}

/**
 * Where a round of the work group began: 第 N 轮 · title · its state. The id is what the
 * rounds pane scrolls to, so a round picked there comes into view here.
 */
function RoundDivider({ round }: { round: RoundMark & { round_id?: string } }) {
  const state = runState(round.status);
  // A round that ended well, landed or not, is 「完成」.
  const word = state.tone === "ok" ? "完成" : state.word;
  return <MarkDivider anchor={{ id: `round-${round.id}`, data: { "data-round": round.id } }} label={`第 ${round.n} 轮`} title={round.title} state={{ glyph: state.glyph, word, tone: state.tone }} at={round.at} />;
}

/** The glyph and colour a task's state word takes in a separator, from its tone. */
const SEGMENT_TONE: Record<SegmentMark["word"]["tone"], { glyph: string; tone: string }> = {
  wait: { glyph: "○", tone: "muted" },
  act: { glyph: "●", tone: "accent" },
  check: { glyph: "●", tone: "accent" },
  back: { glyph: "✕", tone: "danger" },
  ok: { glyph: "✓", tone: "ok" },
  you: { glyph: "○", tone: "warn" },
  off: { glyph: "✕", tone: "muted" },
};

/** Where a teammate took a task: #key · title · the task's state; a review says so on hover. */
function SegmentDivider({ segment }: { segment: SegmentMark }) {
  const look = SEGMENT_TONE[segment.word.tone];
  return (
    <MarkDivider
      anchor={{ id: segmentAnchor(segment.id), data: { "data-segment": segment.id } }}
      label={`#${segment.key}`}
      href={`#/runs/${segment.run_id}/tasks/${segment.id}`}
      title={segment.title}
      state={{ ...look, word: segment.word.word, detail: segment.word.detail }}
      at={segment.at}
      tip={segment.role === "reviewer" ? "检查这个任务，点开看任务详情" : "点开看任务详情"}
    />
  );
}

/** A Work this conversation proposed: started (a link to its run) or not. */
function WorkNote({ work }: { work: WorkDecision }) {
  const title = firstLine(work.title);
  return (
    <div className="switch-note" title={`${time(work.at)} · 下一条消息会告诉 agent`}>
      <Icon name="branch" size={13} />
      {work.run_id ? (
        <a href={`#/runs/${work.run_id}`}>开始了一轮「{title}」</a>
      ) : (
        <span>没有开始一轮「{title}」</span>
      )}
      <span className="switch-at">{clock(work.at)}</span>
    </div>
  );
}

/** "模型 Haiku → Sonnet · 推理 Default → Low": only what changed. The agent is told the same with its next message. */
function SwitchNote({ change }: { change: ModelSwitch }) {
  const model = (m: string | null) => (m ? prettyModel(m) : "默认模型");
  const effort = (e: string | null) => (e ? effortLabel(e) : DEFAULT_EFFORT_LABEL);
  const parts: string[] = [];
  if (change.model !== change.from_model) parts.push(`模型 ${model(change.from_model)} → ${model(change.model)}`);
  if (change.effort !== change.from_effort) parts.push(`推理 ${effort(change.from_effort)} → ${effort(change.effort)}`);
  return (
    <div className="switch-note" title={`${time(change.at)} · 下一条消息会告诉 agent 这次切换`}>
      <Icon name="brain" size={13} />
      <span>{parts.join("，")}</span>
      <span className="switch-at">{clock(change.at)}</span>
    </div>
  );
}

const Turn = memo(function Turn({ turn, agent, agents, tree }: { turn: TranscriptTurn; agent: Agent; agents: Agent[]; tree: RunDetail[] }) {
  const running = !!turn.started_at && !turn.completed_at;
  const speaker = useSpeakerName(agent);
  // Which step the conversation shows live, as Steps reports it: the live line leaves that step's
  // command and output out, so the same lines are not written twice (see ShownLive).
  const [shownLive, setShownLive] = useState<string | null>(null);
  const blocks = workGroups(turn.items);
  // The person's answer to a question: the question and the answer, never the text the agent got.
  const answered = answerOf(turn.from);
  return (
    <div className="turn" data-turn={turn.message_id}>
      {fromPerson(turn) ? (
        <>
          <PersonMessage>
            {(turn.input || !turn.attachments?.length) && <Bubble turn={turn} tree={tree} />}
            <TurnFiles agent={agent.id} files={turn.attachments ?? []} />
          </PersonMessage>
          {!turn.started_at && <WaitingTurn turn={turn} agent={agent} />}
        </>
      ) : answered ? (
        <AnswerNote answer={answered} at={turn.sent_at} />
      ) : (
        <PeerMessage turn={turn} agents={agents} tree={tree} />
      )}
      {turn.items.length > 0 && (
        <div className="author ca-chat-by" title={time(turn.started_at ?? turn.sent_at)}>
          <Avatar agent={agent} size={22} />
          <span className="who">{speaker}</span>
        </div>
      )}
      <TurnEnded.Provider value={!!turn.completed_at}>
      <ShownLive.Provider value={{ id: shownLive, set: setShownLive }}>
        {blocks.map((block, i) =>
          block.kind === "steps" ? (
            <Steps key={i} steps={block.steps} live={running && i === blocks.length - 1 ? setShownLive : undefined} />
          ) : (
            <Item key={i} item={block.item} />
          ),
        )}
        {running && <LiveLine agentId={agent.id} since={turn.started_at!} lastOutputAt={turn.last_output_at} items={turn.items} />}
      </ShownLive.Provider>
      </TurnEnded.Provider>
      {turn.completed_at && <TurnFoot turn={turn} />}
      {turn.completed_at && turn.diff && <TurnChanges turn={turn} agent={agent} />}
    </div>
  );
});

/**
 * The person's answer to an agent's question, where it was sent: the question, then
 * 「你的回答」. A default the agent had already gone on with is said on a line of its own.
 */
function AnswerNote({ answer, at }: { answer: AnsweredQuestion; at: string }) {
  return (
    <div className="ca-chat-qa" title={time(at)}>
      <div className="ca-chat-q">{answer.question}</div>
      <div className="ca-chat-a">你的回答：{answer.answer}</div>
      {answer.defaulted && <div className="ca-chat-qa-late">回答前已按默认「{answer.defaulted}」继续</div>}
    </div>
  );
}

function Item({ item }: { item: TranscriptItem }) {
  const action = actionOf(item);
  if (action && item.type === "tool_call") return <ActionCard action={action} call={item} />;
  switch (item.type) {
    case "output":
      return <AgentText text={item.text} />;
    case "error":
      // The gateway refused the whole context, not this request: retrying re-sends the same
      // history and burns the same tokens, so the line says that instead of "报错".
      if (isModerationError(item.message))
        return (
          <OneLine tone="warn" icon={<Icon name="info" size={13} />} title="上下文已被污染" summary={firstLine(item.message)}>
            <div className="moderation-why-text">
              <p>网关的内容审查拦下了这一轮：它扫的是整段上下文，不只是你最后那句话。触发的内容还在历史里，原样重试只会再烧一次 token。</p>
              <p>可以新开一个会话，或先把历史压缩成摘要再继续；仍然要发也可以，只是很可能再被拒一次。</p>
              <pre className="moderation-raw">{item.message}</pre>
            </div>
          </OneLine>
        );
      // One line; the whole message opens under it (a stack trace can be long).
      return (
        <OneLine tone="danger" icon={<Icon name="close" size={13} />} title="报错" summary={firstLine(item.message)}>
          {beyondFirstLine(item.message)}
        </OneLine>
      );
    case "warning":
      return (
        <OneLine tone="warn" icon={<Icon name="info" size={13} />} title="警告" summary={firstLine(item.message)}>
          {beyondFirstLine(item.message)}
        </OneLine>
      );
    default:
      return <SteerItem item={item} />;
  }
}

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

/**
 * A call that changed (or tried to change) the team or the code, as one line: what was asked and
 * what the hub did — refused calls say why, in the hub's words. This is the record to trust over
 * the agent's summary, so the whole reason and the call's arguments open under the line.
 */
function ActionCardDetail({ call }: { call: Extract<TranscriptItem, { type: "tool_call" }> }) {
  const agent = useContext(AgentImageContext);
  const lazy = useToolCallDetail(agent, call, true);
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

function ActionCard({ action, call }: { action: ActionTool; call: Extract<TranscriptItem, { type: "tool_call" }> }) {
  const args = fields(call.detail?.arguments);
  const result = fields(call.detail?.result);
  const raw = toolError(call);
  const refused = toolFailed(call) || /^(conflict|not found|invalid|unsupported)|not recruited/i.test(raw ?? "");
  const running = call.status === "pending" || call.status === "in_progress";
  const str = (v: unknown) => (typeof v === "string" && v ? v : undefined);
  let what = "";
  if (action === "agent_spawn") {
    const name = str(result.agent) ?? str(args.name) ?? "（未命名）";
    const model = str(result.model) ?? str(args.model);
    what = refused ? `想加 ${str(args.name) ?? "一位成员"}${str(args.model) ? `（${str(args.model)}）` : ""}` : `${name}${model ? `（${model}）` : ""}`;
  } else if (action === "agent_retire") what = str(args.name) ?? "";
  else if (action === "agent_set_model") what = `${str(args.name) ?? ""} → ${str(args.model) ?? "默认"}`;
  else what = str(args.task_id) ?? str(args.task) ?? str(args.summary)?.slice(0, 80) ?? "";
  // The hub's words without its machine prefix; the first sentence of them is the gist.
  const reason = raw?.replace(/^(conflict|not found|invalid|unsupported)\s*:\s*/i, "");
  // What a completed call answered, when it answered in words rather than a JSON payload (for a
  // recruit, the name and model above already are the result).
  const answered = Object.keys(result).length ? undefined : plainText(call.detail?.result);
  const summary = (running ? ["进行中", what] : refused ? [what, firstSentence(reason)] : [what, action !== "agent_spawn" && answered && firstSentence(answered)])
    .filter(Boolean)
    .join("：");
  const detail =
    (refused && reason) || call.detail?.arguments || toolCallNeedsDetail(call) ? <ActionCardDetail call={call} /> : undefined;
  return (
    <OneLine
      className="action-line"
      tone={running ? "running" : refused ? "danger" : "ok"}
      icon={running ? <span className="dot accent pulse" /> : <Icon name={refused ? "close" : "check"} size={13} />}
      title={ACTION_LABEL[action]}
      summary={summary}
    >
      {detail}
    </OneLine>
  );
}

/**
 * The tool call whose live output the conversation already shows. `Steps` reports it while it
 * is open; the live line under the turn then leaves that call's command and output out, so the
 * same lines are never written twice (the step is where they belong).
 */
const ShownLive = createContext<{ id: string | null; set: (id: string | null) => void }>({ id: null, set: () => {} });

/**
 * A run of tool calls, commands, file reads and reasoning: folded to one 「过程」 entry,
 * never a count of what it did. Opened, it lists each step, and a
 * step opens to its output. A step that failed tints the entry; why is in the list.
 *
 * `live` is set on the turn's last block while the turn runs: while the newest step is on screen
 * here, Steps says so, and the live line does not repeat it.
 */
function Steps({ steps, live }: { steps: Step[]; live?: (id: string | null) => void }) {
  const [open, setOpen] = useState(false);
  const newest = steps[steps.length - 1];
  const shown = open && newest?.type === "tool_call" ? newest.tool_call_id : null;
  useEffect(() => {
    live?.(shown);
  }, [live, shown]);
  const bad = steps.some(failed);
  return (
    <div className="steps ca-proc">
      <button type="button" className={`ca-proc-toggle ${bad ? "bad" : ""}`} onClick={() => setOpen(!open)} aria-expanded={open} title={bad ? "有一步没有成功，展开看原因" : "工具调用、命令和读写的文件"}>
        <ChevronRight size={14} strokeWidth={1.75} absoluteStrokeWidth aria-hidden="true" className="ca-proc-chev" />
        过程
      </button>
      {open && (
        <div className="ca-proc-list">
          {steps.map((s, i) => (
            <StepRow key={i} step={s} />
          ))}
          <StepProducts steps={steps} />
        </div>
      )}
    </div>
  );
}

function StepRow({ step }: { step: Step }) {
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
  return <ToolStep step={step} />;
}

type ToolCall = Extract<TranscriptItem, { type: "tool_call" }>;

/** Output lines shown under a running command. */
const LIVE_LINES = 4;
/** Output lines shown when a step is opened. */
const OPEN_LINES = 400;

/** The session's working directory, for shortening paths in tool lines. */
const CwdContext = createContext<string | undefined>(undefined);

/** One tool call; a click opens what it did (output, exit code, diffs, arguments). */
function ToolStep({ step }: { step: ToolCall }) {
  const [open, setOpen] = useState(false);
  const d = step.detail;
  const running = step.status === "in_progress" || step.status === "pending";
  // Failed, or refused with its reason in the detail: either way nothing was changed.
  const bad = toolFailed(step);
  const code = d?.exit_code;
  const cwd = useContext(CwdContext);
  // A failed edit carries the diff the model meant to make: showing +N −M would claim a change
  // that never happened.
  const changes = toolChanges(step).flatMap((c) => parseDiff(c.diff, c.path));
  const hasImages = (!!d?.result && extractToolImages(d.result).images.length > 0) || (!!d?.arguments && extractToolImagePaths(d.arguments).length > 0);
  if (bad) {
    // One line, like a result card: ✕, the call, and why it failed; the detail opens below.
    const reason = firstLine(hasImages ? extractToolImages(toolError(step) ?? "").text : toolError(step));
    const more = !!(d || step.output || toolCallNeedsDetail(step));
    return (
      <div className="tool-step failed">
        <OneLine
          tone="danger"
          icon={<><Icon name="close" size={13} />{hasImages && <span className="tool-image-indicator" aria-label="含图片"><ImageIcon size={14} /></span>}</>}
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
  const more = !!(d || step.output || toolCallNeedsDetail(step));
  return (
    <div className="tool-step">
      <button className="tool" onClick={() => more && setOpen(!open)} aria-expanded={more ? open : undefined} disabled={!more} title={step.title}>
        <span className={`dot ${tone}`} />
        <span className="title">{stepLine(step, cwd)}</span>
        {hasImages && <span className="tool-image-indicator" aria-label="含图片"><ImageIcon size={14} /></span>}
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

function ToolDetailView({ step, changes }: { step: ToolCall; changes: DiffFile[] }) {
  const agent = useContext(AgentImageContext);
  const lazy = useToolCallDetail(agent, step, true);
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
    for (const path of paths) void loadAgentImage(agent, path).then((value) => {
      if (active) setLoaded((old) => ({ ...old, [path]: value }));
    });
    return () => { active = false; };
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
  // A failed call says why, first: detail.error when there is one, else the tool's own words.
  const rawError = toolFailed(resolvedStep) ? toolError(resolvedStep) : undefined;
  const error = rawError ? extractToolImages(rawError).text : undefined;
  // The result may be the very words shown above as the reason: one copy is enough.
  const extracted = d?.result != null ? extractToolImages(d.result) : undefined;
  const resultImages = (extracted?.images ?? []).map((src, i) => ({ src, alt: `${resolvedStep.title} 图片 ${i + 1}`, caption: paths.filter((path) => loaded[path]?.src === src).join("、") || undefined }));
  const pathImages = paths.flatMap((path) => loaded[path]?.src && !extracted?.images.includes(loaded[path].src!) ? [{ src: loaded[path].src!, alt: `${resolvedStep.title} 图片`, caption: path }] : []);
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
          {paths.map((path) => loaded[path]?.error ? <div className="tool-image-error" key={path}>{path}：{loaded[path].error}</div> : !loaded[path] ? <div className="tool-image-loading" key={path}>{path}：加载中…</div> : null)}
        </>
      )}
      {d?.result != null && (
        <>
          <div className="tool-result-heading"><span className="muted tiny">结果</span><button className="ghost tiny" onClick={() => void writeClipboard(d.result!)}>复制原始结果</button></div>
          <ToolImages images={resultImages} />
          {result && result !== error && <pre className="out">{result}</pre>}
        </>
      )}
    </div>
  );
}

/** "70ms" under a second, else like `duration`. */
const took = (ms: number) => (ms < 1000 ? `${ms}ms` : duration(ms));

/** The two view switches beside ⋯ (an icon each, the word in its tip): the side and the tool column. */
type ViewToggle = { key: string; tip: string; icon: IconName; on: boolean; onPick: () => void };

/**
 * The view switches: the side (信息栏, or the round beside a team conversation) and the tool
 * column stand beside ⋯ as two icon buttons, lit while open; the terminal and 置顶 stay in ⋯.
 * The side is offered only where it fits (or to fold it away when it shows).
 */
function useViewItems(pin: string): { toggles: ViewToggle[]; items: HeaderMenuItem[] } {
  const { state, peek } = useLayout();
  const { right, bottom } = state.docks;
  const float = usePlatform().layout !== "wide";
  const shows = useTabShows();
  const termScope = useTerminalScope();
  const bottomShows = !float && bottom.open && bottom.tabs.some(shows);
  const below = shownTab({ ...bottom, tabs: bottom.tabs.filter(shows) });
  // `narrow`: the side is not showing beside the conversation (folded, or no room for it).
  const { narrow, canShowRail } = useSideSlot();
  const pinned = usePinned().has(pin);
  const toolsOpen = right.open || (float && peek);
  const toggles: ViewToggle[] = [];
  if (!narrow || canShowRail) toggles.push({ key: "rail", tip: "侧栏", icon: "sidebar", on: !narrow, onPick: toggleRail });
  toggles.push({ key: "tools", tip: "工具", icon: "panel", on: toolsOpen, onPick: toolsOpen ? closeTools : toggleTools });
  const items: HeaderMenuItem[] = [];
  if (terminalsAvailable() && termScope)
    items.push({
      key: "terminal",
      label: bottomShows ? "收起终端" : "终端",
      sub: `快捷键 ${shortcut(shortcutPlatform, "Ctrl+`", true)}`,
      icon: "terminal",
      onPick: () => toggleTerminal(below && isTermTab(below) ? below : null, bottomShows),
    });
  items.push({ key: "pin", label: pinned ? "取消置顶" : "置顶", sub: "放到列表最上面", icon: "pin", onPick: () => togglePinned(pin) });
  return { toggles, items };
}

/**
 * The bottom of a running turn: `••• 42s · 运行命令`, and under it what it is producing now (the
 * newest step, a running command's last lines) so a person can see it move. With nothing new for
 * `QUIET_AFTER` seconds the line says how long, instead of pretending to work.
 */
function LiveLine({
  agentId,
  since,
  lastOutputAt,
  items,
}: {
  agentId: string;
  since: string;
  lastOutputAt?: string;
  items: TranscriptItem[];
}) {
  const cwd = useContext(CwdContext);
  const follow = useContext(Follow);
  const [now, setNow] = useState(Date.now());
  const pulse = usePulse(agentId);
  const seenAt = quietBaseline({ lastOutputAt, since, pulseAt: pulse?.at });
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, []);
  // This line grows on its own (a new tail line, the quiet notice) without the conversation
  // re-rendering, so it keeps the person at the bottom itself.
  useLayoutEffect(() => {
    const el = follow?.el.current;
    if (el && follow?.stick.current && el.scrollHeight - el.scrollTop - el.clientHeight >= 1) el.scrollTop = el.scrollHeight;
  });
  const shown = useContext(ShownLive);
  const info = useContext(LiveInfo);
  const last = items[items.length - 1];
  // A running step whose command and output are already on screen (the open steps at the end of
  // the turn): the status row says enough; repeating it here would write the same output twice.
  const onScreen = last?.type === "tool_call" && shown.id === last.tool_call_id;
  const current = onScreen ? undefined : liveNow(items, cwd);
  const quiet = seenAt !== undefined ? quietSeconds(seenAt, now) : 0;
  return (
    <div className="working live-turn">
      <div className="working-row">
        <span className={`busy-dots ${quiet >= QUIET_AFTER ? "still" : ""}`} aria-hidden="true">
          <i />
          <i />
          <i />
        </span>
        <span className="muted small">{duration(now - new Date(since).getTime())}</span>
        <span>· {liveActivity(items)}</span>
        {info && <LiveExtras agentId={info.agentId} task={info.task} siblings={info.siblings} />}
      </div>
      {current && (
        <div className="working-now" title={current.title}>
          {current.title}
        </div>
      )}
      {current?.output && (
        <pre className="working-out" aria-label="最新输出" title={current.output.hidden ? `前面还有 ${current.output.hidden} 行` : undefined}>
          {current.output.lines.join("\n")}
        </pre>
      )}
      {quiet >= QUIET_AFTER && <div className="muted small">已 {quiet} 秒没有新输出</div>}
    </div>
  );
}

const STOP_TEXT: Record<string, string> = {
  cancelled: "本轮已中断",
  error: "本轮出错结束",
  max_tokens: "达到输出上限",
  max_turn_requests: "达到单轮请求上限",
  refusal: "agent 拒绝了这次请求",
  interrupted: "本轮随上一个 hub 中断，结果未知，未自动重跑",
};

/** Under a finished turn only when it did not end normally: why it stopped. */
function TurnFoot({ turn }: { turn: TranscriptTurn }) {
  const reason = turn.stop_reason && turn.stop_reason !== "end_turn" ? turn.stop_reason : null;
  if (!reason) return null;
  const start = turn.started_at ?? turn.sent_at;
  return (
    <div className={`turn-note ${reason === "error" || reason === "interrupted" ? "danger" : ""}`} title={range(start, turn.completed_at)}>
      {STOP_TEXT[reason] ?? reason}
    </div>
  );
}

/**
 * A turn that changed files ends with 「查看改动」: its diff opens in the tool column. No count of
 * files or lines; the paths are in the hover text.
 */
function TurnChanges({ turn, agent }: { turn: TranscriptTurn; agent: Agent }) {
  const files = turn.diff!.files;
  if (!files.length) return null;
  return (
    <button type="button" className="v3-link ca-chat-changes" onClick={() => openTool("changes", { agent: agent.name, turn: turn.message_id })} title={files.map((f) => f.path).join("\n")}>
      查看改动
    </button>
  );
}
