import { useEffect, useState } from "react";
import type { Agent } from "@bindings/Agent";
import { api, errorText } from "../../api";
import { usePlugins } from "../../state/hub";
import { effortOf, speedOf } from "../../lib/models";
import { speedKept } from "../../lib/modelSelection";
import { reasoningChoices, reasoningText } from "../../lib/reasoning";
import { usePlatform } from "../../platform";
import { shortcut, shortcutPlatform } from "../../lib/shortcuts";

export function useModelPick(agent: Agent) {
  const plugins = usePlugins();
  const [error, setError] = useState<string>();

  const apply = (model: string | null, nextEffort?: string, nextSpeed?: string) =>
    api.setModel(agent.id, model, nextEffort, nextSpeed).then(
      () => setError(undefined),
      (err) => setError(errorText(err)),
    );

  const { layout, input } = usePlatform();
  const modelShortcut = layout !== "narrow" && input !== "touch" ? `（${shortcut(shortcutPlatform, "Ctrl+Shift+M")}）` : "";
  const [openSignal, setOpenSignal] = useState(0);
  const info = plugins.data?.find((p) => p.name === agent.plugin);
  const models = info?.models ?? [];
  // A model the CLI reports levels for takes exactly those, which may be none at all; one it
  // does not name takes the plugin's list. Speed tiers come the same way, per model.
  const choices = reasoningChoices(info, agent.model);
  const effort = effortOf(agent.config);
  const activeEffort = effort && choices.levels.some((l) => l.value === effort) ? effort : "";
  const configuredSpeed = speedOf(agent.config);
  const speed = speedKept(choices.speeds, configuredSpeed);
  const reasoning = reasoningText(choices, { model: agent.model, effort: activeEffort, speed });

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.key.toLowerCase() === "m") {
        e.preventDefault();
        setOpenSignal((n) => n + 1);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  // Another model keeps the effort and the speed only when it takes them too.
  const pickModel = (m: string | null) => {
    const next = reasoningChoices(info, m);
    const clearEffort = effort && !next.levels.some((l) => l.value === effort) ? "" : undefined;
    const clearSpeed = configuredSpeed && !speedKept(next.speeds, configuredSpeed) ? "" : undefined;
    void apply(m, clearEffort, clearSpeed);
  };

  return { error, apply, pickModel, models, choices, activeEffort, speed, reasoning, modelShortcut, openSignal };
}
