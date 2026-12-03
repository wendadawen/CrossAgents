import type { Run } from "@bindings/Run";
import { full as time } from "../../lib/time";
import { stClass } from "../../lib/taskWord";
import { ChipMenu, type MenuItem } from "../../ui/Menu";
import { navigate } from "../../state/router";
import { runWord } from "./runModel";
import workStyles from "./WorkSide.module.css";

/**
 * 第 N 轮 ⌄ at the top of the side: every round one item (its state word and its title), the
 * deleted ones listed under them; picking one moves the conversation to it.
 */
export function RoundPicker({
  workId,
  rounds,
  selected,
  deleted,
}: {
  workId: string;
  rounds: Run[];
  selected?: Run;
  deleted: { id: string; title: string; at: string }[];
}) {
  if (!selected) return null;
  const n = rounds.findIndex((r) => r.id === selected.id) + 1;
  const items: MenuItem[] = [
    ...rounds
      .map((run, i): MenuItem => {
        const word = runWord(run);
        return {
          kind: "item",
          key: run.id,
          label: (
            <span className={workStyles.roundItem}>
              <span>第 {i + 1} 轮</span>
              <span className={`v3-st ${stClass(word.tone)}`}>{word.word}</span>
            </span>
          ),
          sub: run.title,
          subDir: "ltr",
          searchText: run.title,
          on: run.id === selected.id,
          onPick: () => navigate("work", workId, run.id),
        };
      })
      .reverse(),
    ...(deleted.length ? [{ kind: "header", key: "h-deleted", label: "已删除" } satisfies MenuItem] : []),
    ...deleted.map(
      (d): MenuItem => ({
        kind: "item",
        key: `deleted-${d.id}`,
        label: d.title,
        sub: `删除于 ${time(d.at)}`,
        subDir: "ltr",
        disabled: true,
        onPick: () => {},
      }),
    ),
  ];
  return (
    <ChipMenu
      className={workStyles.roundPick}
      menuClassName="ca-round-menu"
      label={
        <>
          第 {n} 轮
          {rounds.length > 1 && <span className={workStyles.roundOf}> / {rounds.length}</span>}
        </>
      }
      title="这个团队的每一轮"
      items={items}
    />
  );
}
