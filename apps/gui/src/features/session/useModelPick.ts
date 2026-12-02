import { useState } from "react";
import type { Agent } from "@bindings/Agent";
import { api, errorText } from "../../api";
import { usePlugins } from "../../state/hub";

export function useModelPick(agent: Agent) {
  const plugins = usePlugins();
  const [error, setError] = useState<string>();

  const apply = (model: string | null, nextEffort?: string, nextSpeed?: string) =>
    api.setModel(agent.id, model, nextEffort, nextSpeed).then(
      () => setError(undefined),
      (err) => setError(errorText(err)),
    );

  return { plugins: plugins.data, error, apply };
}
