import type { ReactNode } from "react";
import type { ExecutionActivity } from "@bindings/ExecutionActivity";
import type { Agent } from "@bindings/Agent";
import type { HumanItem } from "@bindings/HumanItem";
import type { LandPolicy } from "@bindings/LandPolicy";
import type { PlanApproval } from "@bindings/PlanApproval";
import type { RunDetail } from "@bindings/RunDetail";
import type { Run } from "@bindings/Run";
import type { Task } from "@bindings/Task";
import { ErrorBox } from "../../ui";
import { RoundSettings } from "./RoundSettings";
import { linesOf } from "./runModel";
import { runWord } from "../../lib/runDelivery";
import { usePlatform } from "../../platform";
import { Progress } from "./RunSideProgress";
import { RunNeedsView } from "./RunSideNeeds";
import { RunSideTasks } from "./RunSideTasks";
import workStyles from "./WorkSide.module.css";

/** The round's side: progress, what waits on the person, tasks, settings, and team panel. */
export function RunSideView({
  run,
  tasks,
  tasksLoading,
  activity,
  taskActivity,
  agents,
  asks,
  picker,
  ending,
  selectedTask,
  detail,
  agentId,
  questionId,
  questionError,
  onPlanDone,
  teamPanel,
  onContinue,
  onSavePolicy,
  onAnswer,
  onDismiss,
}: {
  run: Run;
  tasks: Task[];
  tasksLoading: boolean;
  activity?: ExecutionActivity;
  taskActivity?: Record<string, ExecutionActivity | undefined>;
  agents?: Agent[];
  asks: HumanItem[];
  picker?: ReactNode;
  ending?: ReactNode;
  selectedTask?: string;
  detail: { data?: RunDetail; error?: string };
  agentId?: string;
  questionId?: string;
  questionError?: string;
  onPlanDone: () => void;
  teamPanel: ReactNode;
  onContinue: () => Promise<void>;
  onSavePolicy: (body: { plan_approval?: PlanApproval; land?: LandPolicy }) => Promise<Run["config"]["policy"]>;
  onAnswer: (itemId: string, value: string) => Promise<void>;
  onDismiss: (itemId: string) => Promise<void>;
}) {
  const narrow = usePlatform().layout === "narrow";
  const lines = linesOf(run, tasks, agents, taskActivity, agentId, detail.data?.task_verification);
  const word = runWord(run, activity);

  return (
    <div className={workStyles.workSide}>
      <Progress
        run={run}
        word={word}
        tasks={tasks}
        lines={lines}
        picker={picker}
      />
      {detail.error && !selectedTask && <ErrorBox error={detail.error} />}
      <RunNeedsView
        ending={ending}
        run={run}
        asks={asks}
        agents={agents}
        questionId={questionId}
        questionError={questionError}
        onPlanDone={onPlanDone}
        onContinue={onContinue}
        onAnswer={onAnswer}
        onDismiss={onDismiss}
      />
      <RunSideTasks
        run={run}
        tasks={tasks}
        lines={lines}
        activity={activity}
        loading={tasksLoading}
        agents={agents}
        narrow={narrow}
        selectedTask={selectedTask}
        detail={detail}
      />
      <RoundSettings run={run} onSavePolicy={onSavePolicy} />
      {teamPanel}
    </div>
  );
}
