import type { ExecutionActivity } from "@bindings/ExecutionActivity";
import type { Run } from "@bindings/Run";
import { awaitsLanding } from "../../lib/runDelivery";
import { Ending } from "./RunEnding";

/** Show the round's finalization controls as soon as the round is ready to close or land. */
export function WorkRoundEnding({ run, activity, allEnded, roundNo, onDone }: {
  run: Run;
  activity?: ExecutionActivity;
  allEnded: boolean;
  roundNo: number;
  onDone: () => void;
}) {
  const closing = run.status === "running" && activity === "working" && allEnded;
  const landable = awaitsLanding(run);
  if (!closing && !landable && !["completed", "failed"].includes(run.status)) return null;
  return <Ending key={run.id} run={run} closing={closing} onDone={onDone} title={closing ? `第 ${roundNo} 轮在收尾` : undefined} />;
}
