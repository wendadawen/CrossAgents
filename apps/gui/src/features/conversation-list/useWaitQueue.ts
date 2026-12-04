import { useEffect, useMemo, useRef, useState } from "react";
import { api, errorText } from "../../api";
import { useFeatureSupport } from "../../lib/features";
import { useAgents } from "../../state/agents";
import { useWorks } from "../../state/hub";
import { useRunTree } from "../../state/runTree";
import { useQuestions } from "../../state/humanItems";

/** A handled 「等你」 card stays this long as one line with its result. */
const RESULT_MS = 2800;

/** Re-render every `ms` so the rows' times and the waits' ages stay true. */
function useNow(ms: number): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), ms);
    return () => window.clearInterval(timer);
  }, [ms]);
  return now;
}

export function useWaitQueue<
  TItem extends { id: string; since: string | null; doneWord: string },
  TEntry,
>(helpers: {
  toWaitItems: (input: {
    items: NonNullable<ReturnType<typeof useQuestions>["data"]>["items"];
    runs: NonNullable<ReturnType<typeof useRunTree>["data"]>;
    agents: NonNullable<ReturnType<typeof useAgents>["data"]>;
    works: NonNullable<ReturnType<typeof useWorks>["data"]>;
    now: number;
  }) => TItem[];
  doneWordFor: (item: TItem, text: string) => string;
  waitResult: (item: { doneWord: string; since: string | null }, now: number) => string;
  toEntry: (item: TItem, state: { busy?: boolean; error?: string; result?: string }) => TEntry;
}) {
  const { toWaitItems, doneWordFor, waitResult, toEntry } = helpers;
  const now = useNow(60_000);
  const workSupport = useFeatureSupport("work");
  const agents = useAgents();
  const works = useWorks(!workSupport.known || (workSupport.show && !workSupport.disabled));
  const questions = useQuestions();
  const runTree = useRunTree();

  const waits = useMemo(
    () => toWaitItems({ items: questions.data?.items ?? [], runs: runTree.data ?? [], agents: agents.data ?? [], works: works.data ?? [], now }),
    [toWaitItems, questions.data, runTree.data, agents.data, works.data, now],
  );
  const [finished, setFinished] = useState<ReadonlyMap<string, { item: TItem; word: string; index: number }>>(new Map());
  const [busy, setBusy] = useState<ReadonlySet<string>>(new Set());
  const [errors, setErrors] = useState<ReadonlyMap<string, string>>(new Map());
  const timers = useRef<number[]>([]);
  useEffect(() => () => timers.current.forEach((t) => window.clearTimeout(t)), []);

  const handle = async (item: TItem, act: () => Promise<unknown>, word: string, reload: () => void) => {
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
  const answer = (item: TItem, text: string) => handle(item, () => api.answer(item.id, text), doneWordFor(item, text), questions.reload);
  const merge = (item: TItem) => handle(item, () => api.landRun(item.id, "merge"), item.doneWord, runTree.reload);

  const entries: TEntry[] = useMemo(() => {
    const out: TEntry[] = waits.map((item) => toEntry(item, { busy: busy.has(item.id), error: errors.get(item.id), result: finished.get(item.id)?.word }));
    for (const f of finished.values()) {
      const exists = waits.some((w) => w.id === f.item.id);
      if (!exists) out.splice(Math.min(f.index < 0 ? out.length : f.index, out.length), 0, toEntry(f.item, { result: f.word }));
    }
    return out;
  }, [waits, busy, errors, finished, toEntry]);

  return { now, agents, works, runTree, waits, entries, answer, merge };
}
