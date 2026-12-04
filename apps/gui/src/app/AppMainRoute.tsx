import type { ReactNode } from "react";
import { HomeView } from "../features/home";
import { SessionView } from "../features/session";
import type { WorkContext } from "../lib/useWorkContext";
import { useVersionMismatch } from "../hubEvents";
import { NarrowBackButton } from "../shell/BackButton";
import type { ToolControl } from "../state/paneTypes";
import { stepBack } from "../state/router";
import { SettingsView } from "../views/Settings";
import { ErrorBox } from "../ui";
import { WorkView } from "../views/Work";
import { VersionMismatchView } from "./VersionMismatchView";

/** Main column route switcher and narrow-layout page header. */
export function AppMainRoute({
  route,
  section,
  a,
  b,
  c,
  redirect,
  context,
  toolControl,
  shellHeader,
}: {
  route: readonly string[];
  section: string | undefined;
  a: string | undefined;
  b: string | undefined;
  c: string | undefined;
  redirect: string[] | null;
  context: WorkContext;
  toolControl: ToolControl;
  shellHeader: { title: string } | null;
}) {
  const mismatch = useVersionMismatch();
  let main: ReactNode;
  switch (redirect ? "" : section) {
    case "new":
      main = <HomeView />;
      break;
    case "s":
      main = a && context.target.loading ? (
        <section className="pane">
          <div className="topbar">
            <NarrowBackButton onClick={() => stepBack(route)} />
            <span className="title">{context.agents.error ? "加载失败" : "加载中…"}</span>
          </div>
          {context.agents.error && <div className="page-inner"><ErrorBox error={context.agents.error} /><button className="ghost small" onClick={context.agents.reload}>重试</button></div>}
        </section>
      ) : a && context.target.workId ? (
        <WorkView
          key={`${context.target.workId}:${a}`}
          context={context}
          toolControl={toolControl}
          focusMessageId={b === "m" ? c : undefined}
          focusSegment={b === "segment" ? c : undefined}
        />
      ) : a ? (
        <SessionView
          key={a}
          name={a}
          toolControl={toolControl}
          questionId={b === "questions" ? c : undefined}
          focusMessageId={b === "m" ? c : undefined}
          focusSegment={b === "segment" ? c : undefined}
        />
      ) : (
        <HomeView />
      );
      break;
    // 一个工作组：主导的对话连续不断，各轮是其中的分隔。
    case "work":
      main = a ? <WorkView key={a} context={context} toolControl={toolControl} confirmDelete={c === "delete"} /> : <HomeView />;
      break;
    case "settings":
      main = <SettingsView page={a} />;
      break;
    default:
      main = <HomeView />;
  }

  return (
    <>
      {shellHeader && (
        <div className="topbar ca-pg-phhead">
          <NarrowBackButton onClick={() => stepBack(route)} />
          <h1 className="title">{shellHeader.title}</h1>
        </div>
      )}
      <main className="main">
        {mismatch ? <VersionMismatchView {...mismatch} /> : main}
      </main>
    </>
  );
}
