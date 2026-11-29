import { useFeatureSupport } from "../lib/features";
import "../usage.css";

/** Where 「工具」 opens: Git when it is on, 偏好 otherwise. */
export function useToolsHome(): string {
  const git = useFeatureSupport("git");
  return git.show && !git.disabled ? "#/git" : "#/expertise";
}

/** The 工具 pages' tabs (docs/design/v3/v3-d-tool.png, without 用量 since v4). */
export function ToolTabs({ section }: { section: string }) {
  const git = useFeatureSupport("git");
  const lessons = useFeatureSupport("lessons");
  const tabs = [
    { id: "git", label: "Git", show: git.show && !git.disabled },
    { id: "expertise", label: "偏好", show: true },
    { id: "lessons", label: "经验", show: lessons.show && !lessons.disabled },
    { id: "extensions", label: "扩展", show: true },
    { id: "nodes", label: "节点", show: true },
  ].filter((t) => t.show);
  return (
    <nav className="ca-tool-tabs ca-tool-strip" aria-label="工具">
      {tabs.map((t) => {
        const on = t.id === section;
        return (
          <a key={t.id} href={`#/${t.id}`} className={on ? "on" : undefined} aria-current={on ? "page" : undefined}>
            {t.label}
          </a>
        );
      })}
    </nav>
  );
}
