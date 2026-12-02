import type { ReactNode } from "react";
import { HomeView } from "../features/home";
import { SessionView } from "../features/session";
import { useVersionMismatch } from "../hubEvents";
import { NarrowBackButton } from "../shell/BackButton";
import { stepBack } from "../state/router";
import { SettingsView } from "../views/Settings";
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
  routeTask,
  shellHeader,
}: {
  route: readonly string[];
  section: string | undefined;
  a: string | undefined;
  b: string | undefined;
  c: string | undefined;
  redirect: string[] | null;
  routeTask: string | undefined;
  shellHeader: { title: string } | null;
}) {
  const mismatch = useVersionMismatch();
  let main: ReactNode;
  switch (redirect ? "" : section) {
    case "new":
      main = <HomeView />;
      break;
    case "s":
      main = a ? (
        <SessionView
          key={a}
          name={a}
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
      main = a ? <WorkView key={a} workId={a} roundId={b} selectedTask={routeTask} confirmDelete={c === "delete"} /> : <HomeView />;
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
