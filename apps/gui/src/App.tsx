import { AppHosts } from "./app/AppHosts";
import { AppMainRoute } from "./app/AppMainRoute";
import { AppShell } from "./app/AppShell";
import { BottomDock } from "./app/BottomDock";
import { useAppRouteState } from "./app/useAppRouteState";
import { useAppShortcuts } from "./app/useAppShortcuts";
import { ConversationListPage } from "./features/conversation-list";
import { AddHostModal, HostRail, HostRailExpandButton, useHostRouteSync } from "./features/hosts";
import { ToolColumn } from "./shell/ToolColumn";
import { Titlebar, inDesktop } from "./shell/titlebar";
import { useSystemNotices } from "./state/notify";
import { stepBack } from "./state/router";

export function App() {
  useSystemNotices();
  const state = useAppRouteState();
  useHostRouteSync(state.activeHostId);
  useAppShortcuts(state);

  const mainCol = (
    <div className="ca-main-col">
      <AppMainRoute
        route={state.route}
        section={state.section}
        a={state.a}
        b={state.b}
        c={state.c}
        redirect={state.redirect}
        routeTask={state.routeTask}
        shellHeader={state.shellHeader}
      />
      {state.below && state.tools && <BottomDock tools={state.tools} />}
    </div>
  );

  const remotePairBridge = window.crossagents?.remoteClient;
  const app = (
    <AppShell
      screen={state.screen}
      listHidden={state.listHidden}
      panelOpen={state.panelOpen}
      onClosePanel={state.onClosePanel}
      detail={state.detail}
      direction={state.direction}
      transitionKey={state.transitionKey}
      pageKey={`${state.section ?? ""}-${state.a ?? ""}`}
      onBack={() => stepBack(state.route)}
      hostRail={<HostRail />}
      list={
        <div className="ca-master">
          <ConversationListPage />
        </div>
      }
      main={mainCol}
      panel={
        state.panelOpen && state.tools ? (
          <div className="drawer">
            <ToolColumn dock="right" {...state.tools} />
          </div>
        ) : null
      }
    >
      <AppHosts tools={state.tools} desktop={inDesktop} />
      <AddHostModal
        onPairRecord={remotePairBridge ? (record) => remotePairBridge.pairWithRecord(record) : undefined}
      />
    </AppShell>
  );
  if (!inDesktop) return app;
  return (
    <div className="window">
      <Titlebar hostRailExpand={<HostRailExpandButton forceShow />} />
      {app}
    </div>
  );
}
