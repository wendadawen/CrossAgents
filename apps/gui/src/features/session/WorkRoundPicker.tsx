import type { Run } from "@bindings/Run";
import type { WorkRound } from "@bindings/WorkRound";
import { full as time } from "../../lib/time";
import { stClass } from "../../lib/taskWord";
import { Dot } from "../../ui/Dot";
import { ChipMenu, type MenuItem } from "../../ui/Menu";
import { navigate } from "../../state/router";
import { runWord } from "../../lib/runDelivery";
import workStyles from "./WorkSide.module.css";

/**
 * 第 N 轮 ⌄ at the top of the side: every round one item (its state word and its title), the
 * deleted ones listed under them; picking one moves the conversation to it.
 */
export function RoundPicker({
  workId,
  agentId,
  rounds,
  places,
  selected,
  deleted,
}: {
  workId: string;
  agentId?: string;
  rounds: Run[];
  places: WorkRound[];
  selected?: Run;
  deleted: { id: string; title: string; at: string; n: number }[];
}) {
  if (!selected) return null;
  const numbers = new Map(places.map((place) => [place.run_id, place.round]));
  const n = numbers.get(selected.id);
  if (n == null) return null;
  const total = places.length;
  const items: MenuItem[] = [
    ...rounds
      .map((run): MenuItem => {
        const word = runWord(run, places.find((place) => place.run_id === run.id)?.activity);
        return {
          kind: "item",
          key: run.id,
          label: (
            <span className={workStyles.roundItem}>
              <span>第 {numbers.get(run.id)} 轮</span>
              <span className={`v3-st ${stClass(word.tone)}`} role="status" aria-label={word.word}>{word.tone === "act" ? <Dot status="doing" label={word.word} /> : word.word}</span>
            </span>
          ),
          metadata: { text: run.title, direction: "ltr" },
          searchText: run.title,
          on: run.id === selected.id,
          onPick: () => agentId ? navigate("s", agentId, "round", run.id) : navigate("work", workId, run.id),
        };
      })
      .reverse(),
    ...(deleted.length ? [{ kind: "header", key: "h-deleted", label: "已删除" } satisfies MenuItem] : []),
    ...deleted.map(
      (d): MenuItem => ({
        kind: "item",
        key: `deleted-${d.id}`,
        label: `第 ${d.n} 轮 · ${d.title}`,
        metadata: { text: `删除于 ${time(d.at)}`, direction: "ltr" },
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
          {total > 1 && <span className={workStyles.roundOf}> / {total}</span>}
        </>
      }
      title="这个团队的每一轮"
      items={items}
    />
  );
}
