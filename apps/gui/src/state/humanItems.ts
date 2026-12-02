import { api } from "../api";
import { useSharedQuestions } from "./hub";
import { navigate } from "./router";

export function useQuestions() {
  return useSharedQuestions();
}

export async function answerHumanItem(itemId: string, value: string): Promise<void> {
  const done = await api.answer(itemId, value);
  if (done.action === "work" && done.run_id) {
    const detail = await api.getRun(done.run_id).catch(() => null);
    if (detail?.run.work_id) navigate("work", detail.run.work_id, detail.run.id);
    else if (detail?.run.planner) navigate("s", detail.run.planner);
  }
}

export async function dismissHumanItem(itemId: string): Promise<void> {
  await api.dismiss(itemId);
}
