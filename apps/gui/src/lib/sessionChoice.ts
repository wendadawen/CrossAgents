// What a new Chat is made as, and the names of a session's states. Pure, so the request body
// is tested without a page (sessionChoice.test.ts).

import type { AgentProfile } from "@bindings/AgentProfile";
import type { CreateAgentRequest } from "@bindings/CreateAgentRequest";
import type { Key } from "./i18n";
import type { ModelPickerProjection } from "./modelPicker.ts";
import { chatTitle } from "./models.ts";

const STATE_KEYS: Record<string, Key> = {
  idle: "session.state.idle",
  busy: "session.state.busy",
  archived: "session.state.archived",
};

/** The dictionary key for a candidate's state; unknown states say so. */
export function sessionStateKey(state: string): Key {
  return STATE_KEYS[state] ?? "session.state.other";
}

/** A model to start a brand-new chat on, and which login of its vendor pays for it. */
export type ChatChoice = { plugin: string; model: string; account?: string };

/**
 * Resolve the chat choice from a remembered pick: keeps `remembered` only if it is currently
 * usable and allowed by `picker`, otherwise falls back to `picker.defaultChoice()`.
 */
export function resolveChatChoice(
  remembered: ChatChoice | undefined,
  picker: Pick<ModelPickerProjection, "isValidChoice" | "defaultChoice">,
): ChatChoice | undefined {
  return picker.isValidChoice(remembered) ? remembered : picker.defaultChoice();
}

/**
 * The agent a new chat is made as (chat mode, no existing session): titled by its first
 * message, with its login and — unless it is one typed with `@` for another vendor — the
 * composer's effort and speed.
 */
export function newChatRequest(choice: ChatChoice, text: string, cwd: string, effort?: string, speed?: string): CreateAgentRequest {
  return {
    topic: chatTitle(text, 60),
    plugin: choice.plugin,
    driver: null,
    model: choice.model,
    role: "worker",
    cwd,
    config: { ...(choice.account ? { account: choice.account } : {}), ...(effort ? { effort } : {}), ...(speed ? { speed } : {}) },
    profile: { avatar: null, color: null } as AgentProfile,
  };
}
