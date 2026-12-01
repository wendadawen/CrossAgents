import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { useAutoHeight } from "./composer/autoHeight";
import type { AccountQuota } from "@bindings/AccountQuota";
import type { Agent } from "@bindings/Agent";
import { api, errorText } from "../api";
import { HeldFiles, useHeld } from "../attach";
import { upsertAgentInCache } from "../hub";
import { sendMessage } from "../outbox";
import { replaceNavigate } from "../router";
import { useIsTouch } from "../lib/useInputMode";
import { useIsNarrow } from "../lib/layout";
import { BrandMark, ErrorBox, Icon, VendorMark, hueOf, useAgents } from "../components";
import { CENTRE_MACHINE } from "../lib/sidebarTree";
import { agentMachineKey, normalizeNodeOs, selectNode, useNodePlugins, useNodes, useSelectedNode } from "../nodes";
import { OsIcon } from "../osIcon";
import { hubSubject } from "../lib/perspective";
import { useHubPerspective } from "../lib/usePerspective";
import { t } from "../lib/i18n";
import { isImeEvent } from "../lib/ime";
import { cursorMode, reasoningChoices, reasoningText, usesVariantReasoning } from "../lib/reasoning";
import { reasoningFooter } from "../reasoningRows";
import { ModelChipLabel } from "../modelChipLabel";
import { preferredAccount } from "../lib/accounts";
import { effortLevels, effortOf, accountOf, speedKept, speedOf, speedsOf } from "../lib/models";
import { useQuota } from "../lib/quotaStore";
import { newChatRequest } from "../lib/sessionChoice";
import { PERMISSION_OPTIONS, configWithPermission, type PermissionChoice } from "../lib/permission";
import { permissionMenuItems } from "../permissionPicks";
import { createAgentOn } from "../teamAgents";
import * as draft from "../lib/draft";
import { PRESETS, presetPolicy, type Preset } from "../lib/policy";
import { defaultTeam, parseTeam, teamOffered, type Choice, type Member } from "../lib/team";
import { sameChoice, useModelChoices } from "../modelChoices";
import { HomeWorkOptions } from "./HomeWorkOptions";
import styles from "./Home.module.css";
import { DEFAULT_INTERVAL_SECONDS, DEFAULT_MAX_ATTEMPTS } from "../lib/continuation";
import { ChipMenu, type MenuItem } from "../menu";
import { mentionsFor, useMention } from "../mention";
import { RemoteDirPicker } from "../RemoteDirPicker";
import "../usage.css";
import { CHATS, homeOf, isChat, selectWorkspace, useSelectedWorkspace, useWorkspaces, wsKey, wsName } from "../workspace";

const DRAFT: draft.Where = { kind: "home" };
const LEAD_KEY = "crossagents.lead";
const MODE_KEY = "crossagents.mode";
const CHAT_MODEL_KEY = "crossagents.chatModel";
const EFFORT_KEY = "crossagents.chatEffort";
const SPEED_KEY = "crossagents.chatSpeed";
const PRESET_KEY = "crossagents.preset";
const TEAM_KEY = "crossagents.team";

/** Who leads a new run: always a new agent on this model, in the workspace picked. */
type Lead = Choice;

/** The remembered lead, when it is a model; an older pick of an existing agent counts as none. */
function asLead(v: unknown): Lead | undefined {
  if (!v || typeof v !== "object") return undefined;
  const { plugin, model, account } = v as Record<string, unknown>;
  if (typeof plugin !== "string" || typeof model !== "string") return undefined;
  return { plugin, model, ...(typeof account === "string" ? { account } : {}) };
}

/** A chat with one agent, or a run a lead plans and a team carries out. */
type Mode = "chat" | "run";

function load<T>(key: string, fallback: T, ok: (v: unknown) => boolean): T {
  try {
    const v: unknown = JSON.parse(localStorage.getItem(key) ?? "null");
    return ok(v) ? (v as T) : fallback;
  } catch {
    return fallback;
  }
}

function save(key: string, value: unknown) {
  try {
    localStorage.setItem(key, JSON.stringify(value));
  } catch {
    // Not remembered; fine.
  }
}

/**
 * Start page, quiet like Claude Code's: a greeting and one composer. Where (a workspace) and
 * who leads (a model) are chips in the composer. Picking a model is enough: the page creates
 * the Leader and the team on it, and the Leader recruits the rest itself.
 * Everything else waits behind the options button.
 */
export function HomeView() {
  const agents = useAgents();
  const nodes = useNodes();
  const selectedNode = useSelectedNode();
  const remoteNodes = (nodes.data ?? []).filter((n) => !n.local);
  const localNode = (nodes.data ?? []).find((n) => n.local);
  const activeRemote = selectedNode
    ? remoteNodes.find((n) => n.id === selectedNode || n.name === selectedNode)
    : undefined;
  const activeNodeId = activeRemote?.id ?? "";
  const isRemoteNode = !!activeRemote;
  const plugins = useNodePlugins(activeNodeId);
  const scope = useSelectedWorkspace();
  const { list: all } = useWorkspaces();
  const targetMachineKey = activeNodeId || CENTRE_MACHINE;
  const everyoneAll = (agents.data ?? []).filter((a) => !a.archived_at);
  const machineAgents = everyoneAll.filter((a) => agentMachineKey(a) === targetMachineKey);
  // Projects scoped to the currently selected execution machine (centre or remote node).
  const list = (() => {
    const map = new Map<string, { key: string; path: string; name: string }>();
    if (!isRemoteNode) {
      for (const w of all) {
        if (w.key === CHATS) continue;
        if (w.runs.length > 0 || w.agents.some((a) => agentMachineKey(a) === CENTRE_MACHINE)) {
          map.set(w.key, { key: w.key, path: w.path, name: w.name });
        }
      }
    }
    for (const a of machineAgents) {
      if (isChat(a)) continue;
      const h = homeOf(a);
      if (!h) continue;
      const k = wsKey(h);
      if (!map.has(k)) map.set(k, { key: k, path: h, name: wsName(h) });
    }
    return [...map.values()].sort((a, b) => a.key.localeCompare(b.key));
  })();
  const current = scope ? list.find((w) => w.key === scope || w.key === wsKey(scope)) : undefined;
  const fallbackScopePath = scope && scope !== CHATS && /[\\/]/.test(scope) ? scope : undefined;
  const [folder, setFolder] = useState<string>();
  const perspective = useHubPerspective();
  // A remote hub or a remote execution node has its folders on that machine: there is no
  // local system dialog for them, so the person types the path on that machine.
  const remote = perspective.remote;
  const manualOnly = remote || isRemoteNode;
  const [pathEntry, setPathEntry] = useState(false);
  const [dirPickerOpen, setDirPickerOpen] = useState(false);
  const [manualPath, setManualPath] = useState("");
  const cwd = folder ?? current?.path ?? fallbackScopePath;
  const [mode, setModeState] = useState<Mode>(() => load<Mode>(MODE_KEY, "chat", (v) => v === "chat" || v === "run"));
  const setMode = (m: Mode) => {
    if (isRemoteNode && m === "run") return;
    setModeState(m);
    save(MODE_KEY, m);
  };
  useEffect(() => {
    if (isRemoteNode && mode === "run") setModeState("chat");
  }, [isRemoteNode, mode]);
  // 文件 → 新建 Chat / 新建 Work while this page is open (menubar.tsx `startNew`).
  useEffect(() => {
    const onMode = (e: Event) => {
      const m = (e as CustomEvent<unknown>).detail;
      if (m === "chat" || m === "run") setModeState(m);
    };
    window.addEventListener("crossagents:mode", onMode);
    return () => window.removeEventListener("crossagents:mode", onMode);
  }, []);
  const [chatPick, setChatPick] = useState<Choice | undefined>(() => load(CHAT_MODEL_KEY, undefined, (v) => !!v && typeof v === "object"));
  // The reasoning effort picked in the composer, for a chat's agent or a run's lead.
  const [effortPick, setEffortState] = useState<string>(() => load(EFFORT_KEY, "", (v) => typeof v === "string"));
  const setEffort = (e: string) => {
    setEffortState(e);
    save(EFFORT_KEY, e);
  };
  // The speed tier picked beside it (Codex's Fast / Ultrafast; "" is Standard).
  const [speedPick, setSpeedState] = useState<string>(() => load(SPEED_KEY, "", (v) => typeof v === "string"));
  const setSpeed = (v: string) => {
    setSpeedState(v);
    save(SPEED_KEY, v);
  };
  // Archived conversations are not picked again.
  const everyone = machineAgents;
  // In a workspace, @-mentions offer only its agents.
  const here = everyone.filter((a) => !cwd || wsKey(a.cwd) === wsKey(cwd));
  // What was typed last time this page was open: leaving it unmounts the composer, and a
  // half-written request with its screenshots should not go with it (lib/draft.ts).
  const kept = useRef(draft.read(DRAFT));
  const [request, setRequest] = useState(kept.current?.text ?? "");
  const [draftNote, setDraftNote] = useState<string>();
  const [picked, setPicked] = useState<Lead | undefined>(() => asLead(load<unknown>(LEAD_KEY, undefined, () => true)));
  // 危险操作怎么处理, for the chat's agent. Left alone it follows whoever is chosen (a new
  // chat follows the default).
  const [chatPerm, setChatPerm] = useState<PermissionChoice>();
  // A work group's 托管 (a chip in the composer, remembered here), and behind the options button
  // what its teammates may do and the team.
  const [preset, setPresetState] = useState<Preset>(() => load<Preset>(PRESET_KEY, "manual", (v) => v === "manual" || v === "semi" || v === "full"));
  const setPreset = (p: Preset) => {
    setPresetState(p);
    save(PRESET_KEY, p);
  };
  const [workPerm, setWorkPerm] = useState<PermissionChoice>();
  const [teamPick, setTeamPick] = useState<Member[] | undefined>(() => parseTeam(load<unknown>(TEAM_KEY, undefined, () => true)));
  const [options, setOptions] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  // Screenshots and files for the first message: the chat's, or the run lead's kickoff. What
  // the agent takes is only known once it exists; the hub checks then and says why.
  const files = useHeld(setError);
  const touch = useIsTouch();
  const narrow = useIsNarrow();
  const ref = useRef<HTMLTextAreaElement>(null);

  // The files come back once, after `useHeld` exists; the text was restored above.
  useEffect(() => {
    if (kept.current?.held.length) files.restore(kept.current.held);
    kept.current = undefined;
  }, []);

  // Kept as you type, a moment after you stop. Images can be too big for the browser's
  // storage: then the text is kept alone and the composer says so rather than losing it
  // silently.
  useEffect(() => {
    const timer = setTimeout(() => {
      const out = draft.write(DRAFT, { text: request, title: "", held: files.held });
      setDraftNote(!out.kept && files.held.length ? t("draft.notKept") : out.dropped ? t("draft.filesTooBig", { n: out.dropped }) : undefined);
    }, 400);
    return () => clearTimeout(timer);
  }, [request, files.held]);

  /** Sent: the draft is done with. */
  const sent = () => {
    draft.forget(DRAFT);
    setDraftNote(undefined);
    files.clear();
  };


  const choose = (lead: Lead) => {
    setPicked(lead);
    save(LEAD_KEY, lead);
  };

  const { offered, modelMenu, choiceLabel, chipLabel } = useModelChoices(plugins.data, narrow);
  const quota = useQuota();
  const [chatWorktree, setChatWorktree] = useState(false);
  const [modelOpenSignal, setModelOpenSignal] = useState(0);
  useEffect(() => {
    const onShortcut = (e: globalThis.KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.key.toLowerCase() === "m") {
        e.preventDefault();
        setModelOpenSignal((n) => n + 1);
      }
    };
    window.addEventListener("keydown", onShortcut);
    return () => window.removeEventListener("keydown", onShortcut);
  }, []);

  // Validate persisted choices against offered models AND usable accounts (falling back when a
  // previously remembered account/agent has since logged out or become unavailable).
  const quotaAccounts = !isRemoteNode && quota.data ? quota.data.accounts : undefined;
  const isUsableAccount = (a: AccountQuota) => a.status.logged_in && !a.at_risk && !a.egress_block;
  const isUsableChoice = (c: Choice): boolean => {
    const plugin = offered.find((p) => p.name === c.plugin && p.models.includes(c.model));
    if (!plugin) return false;
    if (!quotaAccounts) return true;
    const logins = quotaAccounts.filter((a) => a.account.provider === c.plugin);
    if (logins.length === 0) return true;
    if (c.account) {
      const match = logins.find((a) => a.account.id === c.account);
      return !!match && isUsableAccount(match);
    }
    return logins.some(isUsableAccount);
  };
  const firstUsableChoice = ((): Choice | undefined => {
    for (const p of offered) {
      if (!quotaAccounts) return { plugin: p.name, model: p.models[0] };
      const logins = quotaAccounts.filter((a) => a.account.provider === p.name);
      if (logins.length === 0) return { plugin: p.name, model: p.models[0] };
      const usable = logins.filter(isUsableAccount);
      if (usable.length === 0) continue;
      const chosen = logins.length > 1 ? preferredAccount(usable) : undefined;
      const model =
        chosen && !p.models_pinned && chosen.models.length > 0
          ? (p.models.find((m) => chosen.models.some((cm) => cm.id === m)) ?? p.models[0])
          : p.models[0];
      return { plugin: p.name, model, ...(chosen ? { account: chosen.account.id } : {}) };
    }
    return offered[0] ? { plugin: offered[0].name, model: offered[0].models[0] } : undefined;
  })();

  // Who leads: the remembered model if still usable, else the first usable choice.
  const lead: Lead | undefined = picked && isUsableChoice(picked) ? picked : firstUsableChoice;
  const leadPlugin = lead?.plugin;
  const leadModel = lead?.model;
  const where = cwd;

  // A chat needs only a model: the remembered one if still usable, else the first usable choice.
  const chatModel: Choice | undefined = chatPick && isUsableChoice(chatPick) ? chatPick : firstUsableChoice;
  const ready = !busy && !!request.trim() && (mode === "chat" ? !!chatModel : !!lead && !!where);
  // Effort levels of the vendor and model picked: the chat's model, or the run's lead. A
  // model the CLI reports levels for takes exactly those; one it does not name takes the
  // plugin's list.
  const effortPlugin = plugins.data?.find((p) => p.name === (mode === "chat" ? chatModel?.plugin : leadPlugin));
  const effortModel = mode === "chat" ? chatModel?.model : leadModel;
  const levels = effortLevels(effortPlugin?.efforts_by_model?.[effortModel ?? ""] ?? effortPlugin?.efforts);
  const effortWanted = effortPick;
  const effortOn = levels.some((l) => l.value === effortWanted) ? effortWanted : "";
  const effort = effortOn || undefined;
  // Speed tiers of the model picked, the same way: one it does not offer is Standard.
  const speedOn = speedKept(speedsOf(effortPlugin, effortModel), speedPick);
  const speed = speedOn || undefined;
  const activeChoice: Choice | undefined = mode === "chat" ? chatModel : lead;
  const activePlugin = plugins.data?.find((p) => p.name === activeChoice?.plugin);
  // The permission in force: the person's pick, else the default (a new agent follows it).
  const chatPermission: PermissionChoice = chatPerm ?? null;
  // The team a work group starts with: what was remembered here if still offered & usable,
  // else two on the Leader's login and the cheaper sibling of its model.
  const defaults = activeChoice ? defaultTeam(activeChoice, plugins.data?.find((p) => p.name === activeChoice.plugin)?.models ?? []) : [];
  const team = teamPick && teamOffered(teamPick, offered) && teamPick.every(isUsableChoice) ? teamPick : defaults;
  const setTeam = (next: Member[]) => {
    setTeamPick(next);
    save(TEAM_KEY, next);
  };

  /** `agent` on `effort` and `speed`: switched to them first when it asks for others (none means as it is). */
  async function withReasoning(agent: Agent, effort: string | undefined, speed: string | undefined): Promise<Agent> {
    const newEffort = effort && effortOf(agent.config) !== effort ? effort : undefined;
    const newSpeed = speed && speedOf(agent.config) !== speed ? speed : undefined;
    if (!newEffort && !newSpeed) return agent;
    const updated = await api.setModel(agent.id, agent.model, newEffort, newSpeed);
    upsertAgentInCache(updated);
    return updated;
  }

  useAutoHeight(ref, 320, [request]);

  /**
   * An agent with this role, model and login in `dir`, or a new one (the hub names it: a
   * person's name, never the model's).
   *
   * `reuse` is false for the lead and for a work group's teammates: a new conversation (or a
   * new team) must not hand back an agent that already exists, with everything it has said
   * and every group it works for.
   */
  async function agentFor(role: "planner" | "worker", choice: Choice, dir: string, effort?: string, reuse = true, permission?: PermissionChoice, speed?: string): Promise<Agent> {
    const { plugin, model, account } = choice;
    // The picked session leads this run: it cannot also be reused as the default worker.
    const found = reuse && everyone.find((a) => a.role === role && a.plugin === plugin && a.model === model && accountOf(a) === account && wsKey(a.cwd) === wsKey(dir));
    if (found) return withReasoning(found, effort, speed);
    const created = await createAgentOn(role, choice, dir, effort, permission, speed);
    upsertAgentInCache(created);
    return created;
  }

  /**
   * A message starting with `@<model>` (a model a login offers) is a chat on that model, the
   * name taken off the message: "@hy4-preview 你好" talks to Hy4 Preview, it does not ask
   * another model to recruit it. Cursor's menu names the base model, so a bare base the exact
   * IDs do not have picks the first variant the CLI offers for it.
   */
  function leadingModel(text: string): { choice: Choice; rest: string } | undefined {
    const m = /^@(\S+)\s*/.exec(text);
    if (!m) return undefined;
    const wanted = m[1].toLowerCase();
    const pick = (plugin: string, model: string) => {
      // The login picked in the composer when it is the same vendor, else the default one.
      const account = chatModel?.plugin === plugin ? chatModel.account : undefined;
      return { choice: { plugin, model, ...(account ? { account } : {}) }, rest: text.slice(m[0].length).trim() };
    };
    for (const p of offered) {
      const model = p.models.find((x) => x.toLowerCase() === wanted);
      if (model) return pick(p.name, model);
    }
    for (const p of offered) {
      if (!usesVariantReasoning(p.name)) continue;
      const model = p.models.find((x) => cursorMode(x).base.toLowerCase() === wanted);
      if (model) return pick(p.name, model);
    }
    return undefined;
  }

  /** The hub's words, shown as they are. */
  function fail(err: unknown) {
    setError(errorText(err));
  }

  /** A chat is a new agent (named by the hub, the conversation titled by the message) and its
   * first message, or a message to a session that already exists. */
  async function startChat() {
    if (!ready) return;
    setBusy(true);
    setError(undefined);
    try {
      const typed = request.trim();
      // `/model <query>` switches the chat model right from the composer without sending a turn.
      const slashModel = /^\/model(?:\s+(.*))?$/i.exec(typed);
      if (slashModel) {
        const q = (slashModel[1] ?? "").trim().toLowerCase();
        if (!q) {
          setRequest("");
          setModelOpenSignal((n) => n + 1);
          return;
        }
        const hit = offered
          .flatMap((p) => p.models.map((m) => ({ plugin: p.name, model: m })))
          .find((x) => `${x.plugin} ${x.model}`.toLowerCase().includes(q));
        if (hit) {
          const account = chatModel?.plugin === hit.plugin ? chatModel.account : undefined;
          const next: Choice = { ...hit, ...(account ? { account } : {}) };
          setChatPick(next);
          save(CHAT_MODEL_KEY, next);
          setRequest("");
          return;
        }
        setError(`找不到匹配「${q}」的模型`);
        return;
      }
      if (!chatModel) return;
      const lead = leadingModel(typed);
      const choice = lead?.choice ?? chatModel;
      const text = lead?.rest || typed;
      const sameModel = !lead || (lead.choice.plugin === chatModel.plugin && lead.choice.model === chatModel.model);
      const body = newChatRequest(choice, text, cwd ?? "", lead && lead.choice.plugin !== chatModel.plugin ? undefined : effort, sameModel ? speed : undefined);
      const agent = await api.createAgent({
        ...body,
        config: configWithPermission(body.config, chatPermission),
        ...(!isRemoteNode && chatWorktree && cwd ? { worktree: true } : {}),
        ...(isRemoteNode ? { node: activeRemote.id } : {}),
      });
      upsertAgentInCache(agent);
      // Into the conversation at once; the message shows there while the agent starts.
      void sendMessage(agent.id, text, { attachments: uploads() }).catch(() => {});
      sent();
      replaceNavigate("s", agent.id);
    } catch (err) {
      fail(err);
    } finally {
      setBusy(false);
    }
  }

  async function submit() {
    if (mode === "chat") return startChat();
    if (!ready || !lead || !where || !team.length) return;
    setBusy(true);
    setError(undefined);
    try {
      const planner = await agentFor("planner", lead, where, effort, false, undefined, speed);
      // Every teammate is a new agent of its own, never one another work group already uses;
      // the first is the template tasks start from. Everything else is the hub's default:
      // the Leader woken when the round stands still.
      const mates: Agent[] = [];
      for (const m of team) mates.push(await agentFor("worker", m, where, m.effort || undefined, false, workPerm ?? null, m.speed || undefined));
      const run = await api.createRun({
        request: request.trim(),
        title: null,
        planner: planner.id,
        worker: mates[0].id,
        reviewer: null,
        auto_approve: false,
        max_attempts: null,
        team: mates.map((a) => a.id),
        attachments: uploads(),
        policy: {
          ...presetPolicy(preset),
          continuation: { max_attempts: DEFAULT_MAX_ATTEMPTS, interval_seconds: DEFAULT_INTERVAL_SECONDS },
        },
      });
      sent();
      replaceNavigate("runs", run.id);
    } catch (err) {
      fail(err);
    } finally {
      setBusy(false);
    }
  }

  /** The held files as the hub takes them. */
  function uploads() {
    return files.held.map(({ name, mime, data }) => ({ name, mime, data }));
  }

  function onKey(e: KeyboardEvent<HTMLTextAreaElement>) {
    if (isImeEvent(e)) return;
    // Enter sends (Ctrl/Cmd+Enter too); Shift+Enter is a newline, as in a conversation.
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      void submit();
    }
  }

  const pickFolder = window.crossagents?.pickFolder;
  /** Uses the path typed for a remote hub, as if it had come from the dialog. */
  const useManualPath = () => {
    const dir = manualPath.trim();
    if (!dir) return;
    const known = list.find((w) => w.key === wsKey(dir));
    if (known) {
      setFolder(undefined);
      selectWorkspace(known.key);
    } else setFolder(dir);
    setPathEntry(false);
  };
  const pickRemoteDir = (dir: string) => {
    setDirPickerOpen(false);
    setPathEntry(false);
    setManualPath("");
    const known = list.find((w) => w.key === wsKey(dir));
    if (known) {
      setFolder(undefined);
      selectWorkspace(known.key);
    } else {
      setFolder(dir);
    }
  };
  const centreLabel = localNode?.hostname || "中心";
  const browseTargetNode = isRemoteNode ? activeRemote.id : "local";
  const browseTargetLabel = isRemoteNode ? activeRemote.name : centreLabel;
  const browseTargetOs = isRemoteNode ? activeRemote.os : localNode?.os;
  const browseInitialPath = folder ?? current?.path ?? (isRemoteNode ? activeRemote.default_cwd : "");

  const wsItems: MenuItem[] = [
    // A chat may live outside any project; a run always works in one.
    ...(mode === "chat"
      ? [
          {
            kind: "item",
            key: "none",
            label: t("home.noProject"),
            sub: t("home.noProjectHint"),
            icon: <Icon name="chat" size={14} />,
            on: !folder && !current,
            onPick: () => {
              setFolder(undefined);
              selectWorkspace("");
            },
          } satisfies MenuItem,
        ]
      : []),
    ...list.map(
      (w): MenuItem => ({
        kind: "item",
        key: w.key,
        label: w.name,
        sub: w.path,
        icon: <span className={`ws-dot av-${hueOf(w.key)}`} />,
        on: !folder && current?.key === w.key,
        onPick: () => {
          setFolder(undefined);
          selectWorkspace(w.key);
        },
      }),
    ),
    ...(manualOnly
      ? [
          {
            kind: "item",
            key: "browse",
            label: `浏览 ${browseTargetLabel} 目录…`,
            sub: `直接查看并选择 ${browseTargetLabel} 上的文件夹`,
            icon: <Icon name="folder" size={14} />,
            onPick: () => setDirPickerOpen(true),
          } satisfies MenuItem,
          {
            kind: "item",
            key: "path",
            label: isRemoteNode ? `手动输入 ${activeRemote.name} 路径…` : "手动输入中心路径…",
            sub: isRemoteNode
              ? `这个路径在 ${activeRemote.name}（${activeRemote.os}）上`
              : "这个路径在中心那台机器上；建 agent 时 hub 会校验",
            icon: <Icon name="folder" size={14} />,
            onPick: () => {
              if (!manualPath && isRemoteNode && activeRemote.default_cwd) setManualPath(activeRemote.default_cwd);
              setPathEntry(true);
            },
          } satisfies MenuItem,
        ]
      : pickFolder
        ? [
            {
              kind: "item",
              key: "pick",
              label: t("home.pickFolder"),
              icon: <Icon name="folder" size={14} />,
              onPick: async () => {
                const dir = await pickFolder();
                if (!dir) return;
                const known = list.find((w) => w.key === wsKey(dir));
                if (known) {
                  setFolder(undefined);
                  selectWorkspace(known.key);
                } else setFolder(dir);
              },
            } satisfies MenuItem,
          ]
        : []),
  ];

  const switchTargetNode = (nextNodeId: string) => {
    selectNode(nextNodeId);
    setFolder(undefined);
    selectWorkspace("");
    setPathEntry(false);
    setDirPickerOpen(false);
    setManualPath("");
  };
  const presetNow = PRESETS.find((p) => p.key === preset) ?? PRESETS[0];
  const presetItems: MenuItem[] = [
    { kind: "header", key: "preset", label: "托管" },
    ...PRESETS.map((p): MenuItem => ({
      kind: "item",
      key: `preset:${p.key}`,
      label: <span title={p.hint}>{p.label}</span>,
      searchText: p.label,
      on: p.key === preset,
      onPick: () => setPreset(p.key),
    })),
  ];
  const chatPermNow = PERMISSION_OPTIONS.find((o) => o.value === chatPermission) ?? PERMISSION_OPTIONS[0];
  const chatPermItems = permissionMenuItems({
    value: chatPermission,
    onChange: setChatPerm,
    plugin: chatModel?.plugin,
    header: t("home.permission"),
  });
  const nodeItems: MenuItem[] =
    remoteNodes.length > 0
      ? [
          {
            kind: "item",
            key: "node:local",
            label: centreLabel,
            sub: `中心 · 在线${localNode?.plugins?.filter((p) => p.installed).length ? ` · ${localNode.plugins.filter((p) => p.installed).map((p) => p.name).join(" / ")}` : ""}`,
            icon: <OsIcon os={normalizeNodeOs(localNode?.os)} size={14} />,
            on: !isRemoteNode,
            onPick: () => switchTargetNode(""),
          },
          ...remoteNodes.map((n): MenuItem => {
            const installed = (n.plugins ?? []).filter((p) => p.installed).map((p) => p.name);
            return {
              kind: "item",
              key: `node:${n.id}`,
              label: n.name,
              sub: n.online
                ? `在线${installed.length ? ` · ${installed.join(" / ")}` : ` · ${n.os}`}`
                : "离线",
              icon: <OsIcon os={normalizeNodeOs(n.os)} size={14} />,
              on: activeNodeId === n.id,
              disabled: !n.online,
              onPick: () => switchTargetNode(n.id),
            };
          }),
        ]
      : [];

  const leadItems: MenuItem[] = modelMenu(
    (c) => sameChoice(lead, c),
    (c) => choose(c),
  );

  const chatItems = modelMenu(
    (c) => sameChoice(chatModel, c),
    (c) => {
      setChatPick(c);
      save(CHAT_MODEL_KEY, c);
    },
  );
  // Reasoning sits in the model chip's menu, under the models: Effort and Speed rows. A vendor
  // that names the effort in the model ID (Cursor, Antigravity) offers the IDs its CLI has.
  const choices = reasoningChoices(activePlugin, activeChoice?.model);
  const pickVariant = (model: string) => {
    if (!activeChoice) return;
    const next = { ...activeChoice, model };
    if (mode === "chat") {
      setChatPick(next);
      save(CHAT_MODEL_KEY, next);
    } else choose(next);
  };
  const reasoning = reasoningText(choices, { model: activeChoice?.model, effort: effortOn, speed: speedOn });
  const effortFooter = reasoningFooter(choices, { model: activeChoice?.model, effort: effortOn, speed: speedOn, onEffort: setEffort, onSpeed: setSpeed, onVariant: pickVariant });
  const modelLabel = (name: string) => <ModelChipLabel name={name} reasoning={reasoning} />;
  const reasoningTitle = reasoning ? ` · ${reasoning}` : "";
  const wsLabel = folder ? wsName(folder) : current?.name ?? (fallbackScopePath ? wsName(fallbackScopePath) : undefined);
  // @ names a helper: an agent already in this project, or a model to recruit one on.
  const mention = useMention(ref, setRequest, mentionsFor(cwd ? here.filter((a) => !a.config || !(a.config as Record<string, unknown>).spawned_by_agent) : [], offered));
  const missing =
    !agents.data || !plugins.data
      ? undefined
      : isRemoteNode && !activeRemote.online
        ? `节点「${activeRemote.name}」已离线，请在目标机器重新连接中心`
        : !offered.length
          ? isRemoteNode
            ? `节点「${activeRemote.name}」上没有检测到可用的 CLI 模型`
            : t("home.noModels")
          : undefined;

  // The model and its reasoning, one chip: the menu lists the models, its footer the reasoning.
  const setup = (
    <>
      {mode === "chat" && chatModel && (
        <ChipMenu
          className="chip-model"
          icon={<VendorMark plugin={chatModel.plugin} size={14} />}
          label={modelLabel(chipLabel(chatModel))}
          title={`${t("home.model")} · ${choiceLabel(chatModel)}${reasoningTitle}（Ctrl+Shift+M）`}
          items={chatItems}
          searchable
          footer={effortFooter}
          openSignal={modelOpenSignal}
          up
        />
      )}
      {mode === "run" && lead && (
        <ChipMenu
          className="chip-model"
          icon={<VendorMark plugin={lead.plugin} size={14} />}
          label={modelLabel(chipLabel(lead))}
          title={`${t("home.lead")} · ${choiceLabel(lead)}${reasoningTitle}（Ctrl+Shift+M）`}
          items={leadItems}
          searchable
          footer={effortFooter}
          openSignal={modelOpenSignal}
          up
        />
      )}
    </>
  );
  const optionsButton = (
    <button
      type="button"
      className={`icon-btn options-btn ${options ? "on" : ""}`}
      onClick={() => setOptions(!options)}
      aria-expanded={options}
      title={t("home.options")}
      aria-label={t("home.options")}
    >
      <Icon name="sliders" size={15} />
    </button>
  );

  return (
    <div className={`page ca-home-page ${styles.page}`}>
      <div className={`page-inner home ca-home ${styles.home}`}>
        <header className={styles.hero}>
          <div className={styles.brandRow}>
            <BrandMark size={22} />
            <span className={styles.wordmark}>CrossAgents</span>
          </div>
          <h1 className={`ca-home-title ${styles.greeting}`}>{t("home.greeting")}</h1>
        </header>

        <div className={`composer home-composer ${styles.composer}`} onDrop={files.onDrop} onDragOver={files.onDragOver}>
          {mention.menu}
          <HeldFiles files={files.held} onRemove={files.remove} />
          {draftNote && <div className="small dim">{draftNote}</div>}
          <textarea
            onPaste={files.onPaste}
            ref={ref}
            rows={3}
            value={request}
            onChange={(e) => {
              setRequest(e.target.value);
              mention.sync();
            }}
            onClick={mention.sync}
            onKeyDown={(e) => mention.onKeyDown(e) || onKey(e)}
            placeholder={mode === "chat" ? t("home.placeholder") : t("home.runPlaceholder")}
            title={t("home.chatPlaceholder")}
            autoFocus={!touch}
          />
          {pathEntry && (
            <div className="home-path">
              <input
                data-field="cwd"
                value={manualPath}
                onChange={(e) => setManualPath(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && !isImeEvent(e)) {
                    e.preventDefault();
                    useManualPath();
                  } else if (e.key === "Escape") setPathEntry(false);
                }}
                placeholder={
                  isRemoteNode
                    ? `${activeRemote.name} 上的路径，例如 ${activeRemote.default_cwd || "/Users/you/project"}`
                    : `${hubSubject(perspective)}上的路径，例如 /home/me/project 或 C:\\work\\project`
                }
                aria-label={isRemoteNode ? `${activeRemote.name} 上的路径` : `${hubSubject(perspective)}上的路径`}
                autoFocus
              />
              <button type="button" className="primary small" onClick={useManualPath} disabled={!manualPath.trim()}>
                用这个路径
              </button>
              <button type="button" className="ghost small" onClick={() => setDirPickerOpen(true)}>
                浏览目录
              </button>
              <button type="button" className="ghost small" onClick={() => setPathEntry(false)}>
                取消
              </button>
            </div>
          )}
          {dirPickerOpen && (
            <RemoteDirPicker
              node={browseTargetNode}
              label={browseTargetLabel}
              os={browseTargetOs}
              initialPath={browseInitialPath}
              onSelect={pickRemoteDir}
              onClose={() => setDirPickerOpen(false)}
            />
          )}
          {/* Two parts that keep their place in both modes: the chips a start is set up with
              (as in Cursor's box: 单人 / 团队, the model and its reasoning, where, which
              machine) on the left, scrolling sideways when there is no room; the actions stay
              pinned to the bottom right. */}
          <div className={`bar ${styles.bar}`}>
            <div className={`bar-chips ${styles.chips} ${narrow ? styles.narrow : ""}`}>
              <div className={`v3-seg mode-pick ${styles.mode}`} role="radiogroup" aria-label="方式">
                <button type="button" className={mode === "chat" ? "on" : ""} role="radio" aria-checked={mode === "chat"} onClick={() => setMode("chat")} title={t("home.chatHint")}>
                  单人
                </button>
                <button
                  type="button"
                  className={mode === "run" ? "on" : ""}
                  role="radio"
                  aria-checked={mode === "run"}
                  disabled={isRemoteNode}
                  onClick={() => setMode("run")}
                  title={isRemoteNode ? "远程节点只能单人对话，团队请切回中心电脑" : "Leader 拆成任务，分给几个 agent 一起做"}
                >
                  团队
                </button>
              </div>
              {setup}
              <ChipMenu
                className={styles.shrink}
                icon={wsLabel ? <span className={`ws-dot av-${hueOf(wsKey(folder ?? current?.path ?? fallbackScopePath ?? ""))}`} /> : <Icon name={mode === "chat" ? "chat" : "folder"} size={14} />}
                label={wsLabel ?? t(mode === "chat" ? "home.noProject" : "home.chooseWorkspace")}
                title={folder ?? current?.path ?? (mode === "chat" ? t("home.noProjectHint") : "团队在这个项目里做")}
                items={wsItems}
                up
              />
              {nodeItems.length > 0 && (
                <ChipMenu
                  className={styles.shrink}
                  icon={<OsIcon os={normalizeNodeOs(isRemoteNode ? activeRemote.os : localNode?.os)} size={14} />}
                  label={isRemoteNode ? activeRemote.name : centreLabel}
                  title={`执行机器：${isRemoteNode ? `${activeRemote.name}（${activeRemote.os}）` : `${centreLabel}（中心）`}`}
                  items={nodeItems}
                  up
                />
              )}
              {mode === "chat" && (
                <ChipMenu
                  className={styles.shrink}
                  icon={<Icon name="shield" size={14} />}
                  label={chatPermNow.short}
                  title={`${t("home.permission")} · ${chatPermNow.label}：${chatPermNow.hint}`}
                  items={chatPermItems}
                  up
                />
              )}
              {mode === "chat" && !isRemoteNode && !!cwd && (
                <label
                  className={`chip-pick ${styles.worktreeChip} ${chatWorktree ? styles.worktreeOn : ""}`}
                  title="在独立 Git worktree 中开启，不改动当前分支"
                >
                  <input type="checkbox" checked={chatWorktree} onChange={(e) => setChatWorktree(e.target.checked)} />
                  <Icon name="branch" size={13} />
                  <span>worktree</span>
                </label>
              )}
              {mode === "run" && (
                // How far the group goes alone; each level's sentence is its tooltip.
                <ChipMenu
                  className={`chip-preset ${styles.shrink}`}
                  icon={<Icon name="rocket" size={14} />}
                  label={presetNow.label}
                  title={`托管 · ${presetNow.hint}`}
                  items={presetItems}
                  up
                />
              )}
            </div>
            <div className="bar-actions">
              {mode === "run" && optionsButton}
              {files.picker}
              <button
                className="primary send"
                disabled={!ready}
                onClick={submit}
                aria-label={t(mode === "chat" ? "home.send" : "home.start")}
                title={t(mode === "chat" ? "home.sendHint" : "home.startHint")}
              >
                <Icon name="send" size={16} />
              </button>
            </div>
          </div>
        </div>

        {/* The line under the box keeps its place in both modes: turning Chat into Work must
            not move the greeting above it. */}
        <div className="home-note">
          {missing ? (
            <span>{missing}</span>
          ) : null}
        </div>

        {options && mode === "run" && (
          <HomeWorkOptions
            plugins={plugins.data}
            permission={workPerm ?? null}
            onPermission={setWorkPerm}
            team={team}
            fallback={defaults[0]}
            onTeam={setTeam}
          />
        )}
        {error && (
          <div style={{ marginTop: 12 }}>
            <ErrorBox error={error} />
          </div>
        )}

      </div>
    </div>
  );
}
