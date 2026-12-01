// The conversation list column: 「等你 N」 on top, then the
// conversations. This is the one place of the feature that reads hub data and calls the hub:
// answering, allowing, merging, renaming, moving to a project, pinning, archiving, ordering.
// What is shown comes from model.ts (here and in features/wait); the components only draw it.
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { SessionSearchHit } from "@bindings/SessionSearchHit";
import { deliveryOf, useUnread } from "../../activity";
import { api, errorText } from "../../api";
import { useAgents } from "../../components";
import { useHubInfo, useWorks } from "../../hub";
import { connectionPill } from "../../lib/connection";
import { onConvSearch } from "../../lib/convSearch";
import { useFeatureSupport } from "../../lib/features";
import { storedSet, togglePinned, usePinned } from "../../lib/pins";
import { CENTRE_MACHINE, ownChatDir } from "../../lib/sidebarTree";
import { useConnectionState } from "../../lib/useConnection";
import { useRemoteSnapshot } from "../../lib/useRemoteSnapshot";
import { agentMachineKey, useNodes } from "../../nodes";
import { useQuestions } from "../../questions";
import { navigate, useRoute } from "../../router";
import { useRunTree } from "../../runTree";
import { Menu, type MenuItem } from "../../ui/Menu";
import { selectWorkspace, useWorkspaces } from "../../workspace";
import { doneWordFor, toWaitItems, waitResult, WaitList, type WaitEntry, type WaitItem } from "../wait";
import { ConversationList } from "./ConversationList";
import { ListHeader } from "./ListHeader";
import { ListToast } from "./ListToast";
import { moveTo, toConversationListView, type ConversationRow as RowModel, type ConversationGroup } from "./model";
import styles from "./ConversationListPage.module.css";

/** How long the list waits after the last key before asking the hub to search the content. */
const CONTENT_SEARCH_DELAY_MS = 300;
/** A handled 「等你」 card stays this long as one line with its result. */
const RESULT_MS = 2800;

/** The order the person gave rows by dragging, per browser. */
const rowOrder = storedSet("crossagents.listOrder.rows");
/** The order the person gave projects by dragging their heads. */
const groupOrder = storedSet("crossagents.listOrder.groups");

type Toast = { text: string; undo?: () => void };
type Finished = { item: WaitItem; word: string; index: number };
type MenuState = { row: RowModel; step: "main" | "move" };

/** Re-render every `ms` so the rows' times and the waits' ages stay true. */
function useNow(ms: number): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), ms);
    return () => window.clearInterval(timer);
  }, [ms]);
  return now;
}

const go = (route: string) => {
  window.location.hash = route.slice(1);
};

export function ConversationListPage() {
  const route = useRoute();
  const now = useNow(60_000);
  const workSupport = useFeatureSupport("work");
  const agents = useAgents();
  const works = useWorks(!workSupport.known || (workSupport.show && !workSupport.disabled));
  const nodes = useNodes();
  const hubInfo = useHubInfo();
  const questions = useQuestions();
  const runTree = useRunTree();
  const workspaces = useWorkspaces();
  const pinned = usePinned();
  const order = rowOrder.use();
  const gOrder = groupOrder.use();
  const unread = useUnread();
  const connPill = connectionPill(useConnectionState(), useRemoteSnapshot());

  const [query, setQuery] = useState("");
  const [machine, setMachine] = useState("all");
  const searchRef = useRef<HTMLInputElement>(null);
  const [editingKey, setEditingKey] = useState<string | null>(null);
  const [menu, setMenu] = useState<MenuState | null>(null);
  const anchorRef = useRef<HTMLElement | null>(null);
  const [toast, setToast] = useState<Toast | null>(null);
  const toastTimer = useRef<number | undefined>(undefined);

  const say = useCallback((next: Toast) => {
    window.clearTimeout(toastTimer.current);
    setToast(next);
    toastTimer.current = window.setTimeout(() => setToast(null), next.undo ? 6000 : 3200);
  }, []);
  useEffect(() => () => window.clearTimeout(toastTimer.current), []);

  // ⌘K / Ctrl+K and the menu bar focus the search.
  useEffect(
    () =>
      onConvSearch(() =>
        requestAnimationFrame(() => {
          searchRef.current?.focus();
          searchRef.current?.select();
        }),
      ),
    [],
  );

  // 「内容里有」: what the hub finds in the conversations' words, archived ones included.
  const q = query.trim();
  const [content, setContent] = useState<{ query: string; hits: SessionSearchHit[] } | null>(null);
  useEffect(() => {
    if ([...q].length < 2) {
      setContent(null);
      return;
    }
    let live = true;
    const timer = window.setTimeout(() => {
      api.searchSessions(q, { archived: true, limit: 20 }).then(
        (res) => live && setContent({ query: q, hits: res.hits }),
        () => live && setContent({ query: q, hits: [] }),
      );
    }, CONTENT_SEARCH_DELAY_MS);
    return () => {
      live = false;
      window.clearTimeout(timer);
    };
  }, [q]);
  const contentPending = [...q].length >= 2 && content?.query !== q;

  // ---- What waits for the person ----
  const waits = useMemo(
    () => toWaitItems({ items: questions.data?.items ?? [], runs: runTree.data ?? [], agents: agents.data ?? [], works: works.data ?? [], now }),
    [questions.data, runTree.data, agents.data, works.data, now],
  );
  const [finished, setFinished] = useState<ReadonlyMap<string, Finished>>(new Map());
  const [busy, setBusy] = useState<ReadonlySet<string>>(new Set());
  const [errors, setErrors] = useState<ReadonlyMap<string, string>>(new Map());
  const timers = useRef<number[]>([]);
  useEffect(() => () => timers.current.forEach((t) => window.clearTimeout(t)), []);

  const handle = async (item: WaitItem, act: () => Promise<unknown>, word: string, reload: () => void) => {
    setBusy((s) => new Set(s).add(item.id));
    setErrors((m) => {
      const next = new Map(m);
      next.delete(item.id);
      return next;
    });
    try {
      await act();
      const index = waits.findIndex((w) => w.id === item.id);
      setFinished((m) => new Map(m).set(item.id, { item, word: waitResult({ doneWord: word, since: item.since }, Date.now()), index }));
      timers.current.push(
        window.setTimeout(() => {
          setFinished((m) => {
            const next = new Map(m);
            next.delete(item.id);
            return next;
          });
        }, RESULT_MS),
      );
      reload();
    } catch (err) {
      setErrors((m) => new Map(m).set(item.id, errorText(err)));
    } finally {
      setBusy((s) => {
        const next = new Set(s);
        next.delete(item.id);
        return next;
      });
    }
  };
  const answer = (item: WaitItem, text: string) => handle(item, () => api.answer(item.id, text), doneWordFor(item, text), questions.reload);
  const merge = (item: WaitItem) => handle(item, () => api.landRun(item.id, "merge"), item.doneWord, runTree.reload);

  // A handled card keeps its place for a moment, then goes; the hub has usually dropped it by then.
  const entries: WaitEntry[] = useMemo(() => {
    const out: WaitEntry[] = waits.map((item) => ({ item, busy: busy.has(item.id), error: errors.get(item.id), result: finished.get(item.id)?.word }));
    for (const f of finished.values()) {
      if (!out.some((e) => e.item.id === f.item.id)) out.splice(Math.min(f.index < 0 ? out.length : f.index, out.length), 0, { item: f.item, result: f.word });
    }
    return out;
  }, [waits, busy, errors, finished]);

  // ---- The list ----
  const busyAgentIds = useMemo(() => {
    const set = new Set<string>();
    for (const a of agents.data ?? []) {
      const delivery = deliveryOf(a.id);
      if (delivery ? delivery.state !== "idle" : a.status === "running") set.add(a.id);
    }
    return set;
    // `unread` changes with the same notifications as the delivery states.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [agents.data, unread]);
  const failedAgentIds = useMemo(() => new Set(Object.keys(unread).filter((id) => unread[id]?.kind === "error")), [unread]);

  const currentRoute = useMemo(() => {
    const [section, id] = route;
    if (section === "s" && id) {
      const lower = id.toLowerCase();
      const found = (agents.data ?? []).find((a) => a.id === id || a.name.toLowerCase() === lower);
      return `#/s/${encodeURIComponent(found?.id ?? id)}`;
    }
    return section === "work" && id ? `#/work/${encodeURIComponent(id)}` : "";
  }, [route, agents.data]);

  const view = useMemo(
    () =>
      toConversationListView({
        agents: agents.data ?? [],
        works: works.data ?? [],
        runs: runTree.data ?? [],
        nodes: nodes.data ?? [],
        hubName: hubInfo.data?.machine?.hostname,
        waits,
        busyAgentIds,
        failedAgentIds,
        pinned,
        order: { rows: [...order], groups: [...gOrder] },
        query,
        machine,
        currentRoute,
        contentHits: content?.query === q ? content.hits : undefined,
        now,
      }),
    [agents.data, works.data, runTree.data, nodes.data, hubInfo.data, waits, busyAgentIds, failedAgentIds, pinned, order, gOrder, query, machine, currentRoute, content, q, now],
  );

  // ---- What a row's menu and dragging do ----
  const workId = (row: RowModel) => row.key.replace(/^team:/, "");
  const rename = (row: RowModel, title: string) => {
    setEditingKey(null);
    const done = row.kind === "team" ? api.renameWork(row.workId ?? workId(row), title) : api.setTopic(row.agentId!, title);
    done.then(
      () => (row.kind === "team" ? works.reload() : agents.reload()),
      (err) => say({ text: `没能重命名：${errorText(err)}` }),
    );
  };
  const moveRow = (row: RowModel, path: string | null, name: string) => {
    const hubHome = hubInfo.data?.home;
    if (!row.agentId) return;
    if (path === null && !hubHome) {
      say({ text: "没能移出项目：还不知道 hub 的目录" });
      return;
    }
    api.setAgentCwd(row.agentId, path ?? ownChatDir(hubHome!, row.agentId)).then(
      () => {
        agents.reload();
        say({ text: path === null ? `「${row.title}」已移出项目` : `「${row.title}」已移到 ${name}` });
      },
      (err) => say({ text: `没能移动「${row.title}」：${errorText(err)}` }),
    );
  };
  const archive = (row: RowModel, archived: boolean) => {
    if (row.kind === "agent" && !row.agentId) return;
    if (row.kind === "team" && !row.workId) return;
    const set = (on: boolean) =>
      row.kind === "team"
        ? api.archiveWork(row.workId!, on).then(() => {
            works.reload();
            agents.reload();
          })
        : api.archiveAgent(row.agentId!, on).then(() => agents.reload());
    set(archived).then(
      () =>
        say(
          archived
            ? {
                text: `「${row.title}」已归档`,
                undo: () => {
                  setToast(null);
                  set(false).catch((err) => say({ text: `没能恢复：${errorText(err)}` }));
                },
              }
            : { text: `「${row.title}」已恢复` },
        ),
      (err) => say({ text: `没能${archived ? "归档" : "恢复"}：${errorText(err)}` }),
    );
  };
  const reorder = (groupKey: string, key: string, to: number) => {
    const shown = view.groups.find((g) => g.key === groupKey)?.rows.map((r) => r.key) ?? [];
    const next = moveTo(shown, [...order], key, to);
    if (next) rowOrder.replace(next);
  };
  const reorderGroup = (key: string, to: number) => {
    const shown = view.groups.filter((g) => g.kind !== "pinned").map((g) => g.key);
    const next = moveTo(shown, [...gOrder], key, to);
    if (next) groupOrder.replace(next);
  };
  const dropOnProject = (key: string, group: ConversationGroup) => {
    const row = view.groups.flatMap((g) => g.rows).find((r) => r.key === key);
    if (row) moveRow(row, group.projectKey ? group.projectPath : null, group.name);
  };

  const openMenu = useCallback((row: RowModel, anchor: HTMLElement) => {
    anchorRef.current = anchor;
    setMenu({ row, step: "main" });
  }, []);
  const closeMenu = useCallback(() => setMenu(null), []);

  const menuItems = (state: MenuState): MenuItem[] => {
    const { row } = state;
    if (state.step === "move") {
      const here = row.machineKey;
      const items: MenuItem[] = [];
      if (row.projectKey) items.push({ label: "移出项目", disabled: here !== CENTRE_MACHINE, onSelect: () => moveRow(row, null, "") });
      for (const ws of workspaces.list) {
        if (ws.key === row.projectKey) continue;
        const onMachine = ws.agents.length ? ws.agents.some((a) => agentMachineKey(a) === here) : here === CENTRE_MACHINE;
        if (onMachine) items.push({ label: ws.name, onSelect: () => moveRow(row, ws.path, ws.name) });
      }
      return items.length ? items : [{ label: "没有别的项目", disabled: true, onSelect: () => {} }];
    }
    const items: MenuItem[] = [{ label: "重命名", onSelect: () => setEditingKey(row.key) }];
    if (row.movable) {
      items.push({
        label: "移到项目…",
        onSelect: () => {
          // The menu closes on a choice; the project list opens in its place.
          requestAnimationFrame(() => setMenu({ row, step: "move" }));
        },
      });
    }
    if (!row.archived) items.push({ label: row.pinned ? "取消置顶" : "置顶", onSelect: () => togglePinned(row.pinKey) });
    if (row.kind === "agent" || row.kind === "team") {
      items.push(row.archived ? { label: "恢复", onSelect: () => archive(row, false) } : { label: "归档", onSelect: () => archive(row, true) });
    }
    return items;
  };

  const openNew = () => {
    selectWorkspace("");
    navigate("new");
  };

  return (
    <div className={styles.page}>
      <ListHeader
        query={query}
        onQuery={setQuery}
        machines={view.machines}
        machine={machine}
        onMachine={setMachine}
        connection={connPill}
        onConnection={() => navigate("settings", "connection")}
        onNew={openNew}
        onSettings={() => navigate("settings")}
        settingsOn={route[0] === "settings"}
        searchRef={searchRef}
      />
      <div className={styles.scroll} data-scroll>
        {!q && <WaitList entries={entries} onAnswer={answer} onMerge={merge} onOpen={go} />}
        <ConversationList
          view={view}
          currentRoute={currentRoute}
          editingKey={editingKey}
          contentPending={contentPending}
          loading={!agents.data}
          onMenu={openMenu}
          onCloseMenu={closeMenu}
          onRename={rename}
          onEndRename={() => setEditingKey(null)}
          onReorder={reorder}
          onReorderGroup={reorderGroup}
          onMoveToProject={dropOnProject}
          onNew={openNew}
          />
      </div>
      {toast && <ListToast text={toast.text} onUndo={toast.undo} />}
      {menu && <Menu key={menu.step} anchorRef={anchorRef} items={menuItems(menu)} onClose={closeMenu} align="start" />}
    </div>
  );
}

