import type { ExecutionActivity } from "@bindings/ExecutionActivity";
import type { Run } from "@bindings/Run";
import { worksInCheckout } from "../lib/runMode";
import { Ending } from "./Run";

/** Show the round's finalization controls as soon as the round is ready to close or land. */
export function WorkRoundEnding({ run, activity, allEnded, roundNo, onDone }: {
  run: Run;
  activity?: ExecutionActivity;
  allEnded: boolean;
  roundNo: number;
  onDone: () => void;
}) {
  const closing = run.status === "running" && activity === "working" && allEnded;
  const landable = run.status === "completed" && !run.landed && !run.nothing_to_land && worksInCheckout(run);
  if (!closing && !landable) return null;
  return <Ending key={run.id} run={run} closing={closing} onDone={onDone} title={closing ? `第 ${roundNo} 轮在收尾` : undefined} />;
}
