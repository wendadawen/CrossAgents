// A question a worker asked its issuer with task_ask (crates/orchestrator/src/tasks.rs `ask`).
// The hub relays it into the issuer's conversation and ends it with a marker line that names the
// task: `\n\n---\nquestion about task #key (id)`. That message is for the issuer (the lead) to
// answer, not for the person, so the conversation shows it as such. Pure, so it is tested
// (peerQuestion.test.ts); parts.tsx draws it.

// Keep in sync with the marker in crates/orchestrator/src/tasks.rs (`ask`) and brief::task_ref.
const MARKER = /\n\n---\nquestion about task #([^\s()]+) \(([^\s()]+)\)\s*$/;

export type TaskQuestion = {
  /** The task's key, as the conversation names it (`a` in `#a`). */
  key: string;
  /** The task's id, to find it in the run tree. */
  taskId: string;
  /** The question itself, without the marker line. */
  body: string;
};

/** The task a member's question is about, and the question without its marker; undefined for any other text. */
export function taskQuestionOf(text: string): TaskQuestion | undefined {
  const match = MARKER.exec(text);
  if (!match) return undefined;
  return { key: match[1], taskId: match[2], body: text.slice(0, match.index).trimEnd() };
}
