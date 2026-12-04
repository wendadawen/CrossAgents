// The conversation list column: 「等你 N」 on top, then the
// conversations. Wait-queue and row actions live in dedicated hooks; components only draw.
import { useCallback } from "react";
import { navigate, useRoute } from "../../state/router";
import { Menu } from "../../ui/Menu";
import { CrossHostWaitBar, HostRailExpandButton, HostSwitcher, useHosts } from "../hosts";
import { doneWordFor, toWaitItems, waitResult, WaitList, type WaitEntry, type WaitItem } from "../wait";
import { ConversationList } from "./ConversationList";
import styles from "./ConversationListPage.module.css";
import { ListHeader } from "./ListHeader";
import { ListToast } from "./ListToast";
import { useConversationActions } from "./useConversationActions";
import { useConversationSearch } from "./useConversationSearch";
import { useWaitQueue } from "./useWaitQueue";

const go = (route: string) => {
  window.location.hash = route.slice(1);
};

export function ConversationListPage() {
  const route = useRoute();
  const { otherWaitingHosts, totalOtherWaiting, switchHost } = useHosts();
  const toEntry = useCallback(
    (item: WaitItem, s: { busy?: boolean; error?: string; result?: string }): WaitEntry => ({ item, ...s }),
    [],
  );
  const { now, agents, works, runTree, waits, entries, answer, merge } = useWaitQueue<WaitItem, WaitEntry>({
    toWaitItems,
    doneWordFor,
    waitResult,
    toEntry,
  });
  const actions = useConversationActions({ reloadAgents: agents.reload, reloadWorks: works.reload });
  const search = useConversationSearch({
    route,
    agents: agents.data ?? [],
    works: works.data ?? [],
    runs: runTree.data ?? [],
    waits,
    order: actions.order,
    gOrder: actions.gOrder,
    now,
  });

  const openNewInProject = actions.openNewInProject;

  return (
    <div className={styles.page}>
      <ListHeader
        query={search.query}
        onQuery={search.setQuery}
        railExpand={<HostRailExpandButton />}
        hostControl={<HostSwitcher />}
        onNew={actions.openNew}
        onSettings={() => navigate("settings")}
        settingsOn={route[0] === "settings"}
        searchRef={search.searchRef}
      />
      <CrossHostWaitBar
        hosts={otherWaitingHosts}
        total={totalOtherWaiting}
        onSwitch={(hostId) => void switchHost(hostId)}
      />
      <div className={styles.scroll} data-scroll>
        {!search.q && <WaitList entries={entries} onAnswer={answer} onMerge={merge} onOpen={go} />}
        <ConversationList
          view={search.view}
          currentRoute={search.currentRoute}
          editingKey={actions.editingKey}
          contentPending={search.contentPending}
          loading={!agents.data}
          onMenu={actions.openMenu}
          onCloseMenu={actions.closeMenu}
          onRename={actions.rename}
          onEndRename={actions.endRename}
          onReorder={(groupKey, key, to) => actions.reorder(search.view.groups, groupKey, key, to)}
          onReorderGroup={(key, to) => actions.reorderGroup(search.view.groups, key, to)}
          onMoveToProject={(key, group) => actions.dropOnProject(search.view.groups, key, group)}
          onNew={actions.openNew}
          onNewInGroup={openNewInProject}
        />
      </div>
      {actions.toast && <ListToast text={actions.toast.text} onUndo={actions.toast.undo} />}
      {actions.menu && <Menu key={actions.menu.step} anchorRef={actions.anchorRef} items={actions.menuItems(actions.menu)} onClose={actions.closeMenu} align="start" label={actions.menu.step === "move" ? "移到项目" : "更多操作"} />}
    </div>
  );
}
