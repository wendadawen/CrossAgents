import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import type { Agent } from "@bindings/Agent";
import type { Capabilities } from "@bindings/Capabilities";
import type { DeliveryStatus } from "@bindings/DeliveryStatus";
import type { RunDetail } from "@bindings/RunDetail";
import { api, errorText } from "../../api";
import * as drafts from "../../lib/draft";
import { t } from "../../lib/i18n";
import { isImeEvent } from "../../lib/ime";
import { canSteer, composerAction } from "../../lib/steer";
import { usePlatform } from "../../platform";
import { usePlugins } from "../../state/hub";
import { sendMessage } from "../../state/outbox";
import { useHeld } from "../../lib/useHeld";
import { useAutoHeight } from "../../lib/autoHeight";
import { useComposerMenus } from "./useComposerMenus";

export function useComposerState(opts: {
  agent: Agent;
  startRoundWorkId?: string;
  capabilities: Capabilities | null;
  driver: string | null;
  delivery: DeliveryStatus;
  cite?: { n: number; text: string };
  plans: RunDetail[];
  mates: Agent[];
}) {
  const { agent, startRoundWorkId, capabilities, driver, delivery, cite, plans, mates } = opts;
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const [deferred, setDeferred] = useState<string[]>([]);
  const [keepNote, setKeepNote] = useState<string>();
  const [draft, setDraft] = useState("");
  const ref = useRef<HTMLTextAreaElement>(null);

  const citedN = useRef(0);
  useEffect(() => {
    if (!cite || cite.n === citedN.current) return;
    citedN.current = cite.n;
    setDraft((prev) => (prev.trim() ? `${prev.trimEnd()}\n\n${cite.text}\n\n` : `${cite.text}\n\n`));
    ref.current?.focus();
  }, [cite]);

  const plugins = usePlugins();
  const running = delivery.state === "turn";
  const waiting = delivery.state !== "idle";
  const canInterrupt = running && capabilities?.interrupt !== false;
  const steer = canSteer(capabilities);
  const plan = plans.find((d) => !deferred.includes(d.run.id));
  const support = capabilities?.attachments ?? null;
  const files = useHeld(setError, support, driver);
  const platform = usePlatform();
  const touch = platform.input === "touch";
  const narrow = platform.layout === "narrow";

  const { mention, compact, slash, placeholder, shortcutHint } = useComposerMenus({
    agent,
    mates,
    plugins: plugins.data,
    textareaRef: ref,
    setDraft,
    delivery,
    steer,
    canInterrupt,
    narrow,
    touch,
  });

  useAutoHeight(ref, 240, [draft, plan]);

  // Leaving the conversation unmounts the composer, so what was typed and attached is kept
  // under this agent's own key and comes back when you return (lib/draft.ts). Restored once
  // per conversation: a later render must not overwrite what is being typed now.
  const restored = useRef<string | undefined>(undefined);
  useEffect(() => {
    if (restored.current === agent.id) return;
    restored.current = agent.id;
    const kept = drafts.read({ kind: "session", agent: agent.id });
    if (!kept) return;
    setDraft(kept.text);
    if (kept.held.length) files.restore(kept.held);
  }, [agent.id]);

  useEffect(() => {
    if (restored.current !== agent.id) return;
    const timer = setTimeout(() => {
      const out = drafts.write({ kind: "session", agent: agent.id }, { text: draft, title: "", held: files.held });
      setKeepNote(!out.kept && files.held.length ? t("draft.notKept") : out.dropped ? t("draft.filesTooBig", { n: out.dropped }) : undefined);
    }, 400);
    return () => clearTimeout(timer);
  }, [draft, files.held, agent.id]);

  /** `queue`: behind the running turn. `now`: interrupt it and send this. `steer`: into it. */
  async function send(mode: "queue" | "now" | "steer" = "queue") {
    const text = draft.trim();
    const held = files.held;
    if ((!text && !held.length) || busy) return;
    // `/model <query>` switches this session's model from the composer without sending a turn.
    const slashModel = !held.length && agent.plugin !== "external" ? /^\/model\s+(.+)$/i.exec(text) : null;
    if (slashModel) {
      const q = slashModel[1].trim().toLowerCase();
      setBusy(true);
      setError(undefined);
      try {
        const offeredPlugins = plugins.data ?? (await api.listPlugins()).plugins;
        const models = offeredPlugins.find((p) => p.name === agent.plugin)?.models ?? [];
        const hit = models.find((m) => m.toLowerCase().includes(q));
        if (!hit) {
          setError(`当前驱动（${agent.plugin}）找不到匹配「${q}」的模型`);
          return;
        }
        await api.setModel(agent.id, hit);
        setDraft("");
        drafts.forget({ kind: "session", agent: agent.id });
      } catch (err) {
        setError(errorText(err));
      } finally {
        setBusy(false);
      }
      return;
    }
    setBusy(true);
    setError(undefined);
    if (startRoundWorkId) {
      try {
        const attachments = held.map(({ name, mime, data }) => ({ name, mime, data }));
        await api.startWorkRound(startRoundWorkId, { request: text, title: null, attachments });
        setDraft("");
        files.clear();
        drafts.forget({ kind: "session", agent: agent.id });
        setKeepNote(undefined);
      } catch (err) {
        setError(errorText(err));
      } finally {
        setBusy(false);
      }
      return;
    }
    // Shown at once (outbox.ts); a failure puts the text and files back here.
    setDraft("");
    files.clear();
    drafts.forget({ kind: "session", agent: agent.id });
    setKeepNote(undefined);
    try {
      const attachments = held.map(({ name, mime, data }) => ({ name, mime, data }));
      // A failure stays on this message's own row with a retry: the row keeps the
      // text and files, so nothing is put back in the composer and nothing is lost.
      await sendMessage(agent.id, text, { now: mode === "now", steer: mode === "steer", attachments });
    } catch {
      // Said on the row (outbox.ts), in the person's words.
    } finally {
      setBusy(false);
    }
  }

  async function interrupt() {
    try {
      await api.cancelAgent(agent.id);
    } catch (err) {
      setError(errorText(err));
    }
  }

  function onKey(e: KeyboardEvent<HTMLTextAreaElement>) {
    if (isImeEvent(e)) return;
    if (e.key === "Escape") {
      if (canInterrupt) {
        e.preventDefault();
        void interrupt();
      }
      return;
    }
    const action = composerAction({ key: e.key, ctrl: e.ctrlKey || e.metaKey, shift: e.shiftKey, busy: waiting, steer });
    if (!action) return;
    e.preventDefault();
    // A driver that cannot steer answers Ctrl+Enter with "queue" (lib/steer.ts).
    void send(action === "interrupt-send" ? "now" : action === "steer" ? "steer" : "queue");
  }

  return {
    ref,
    touch,
    plan,
    deferred,
    setDeferred,
    busy,
    error,
    keepNote,
    draft,
    setDraft,
    mention,
    compact,
    slash,
    files,
    canInterrupt,
    placeholder,
    shortcutHint,
    send,
    interrupt,
    onKey,
  };
}
