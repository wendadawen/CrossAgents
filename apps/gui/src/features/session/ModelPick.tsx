// Model, reasoning effort and speed in a conversation's composer: switch any of them between
// turns, with favorite models hoisted to the top and the Effort and Speed rows docked inside the
// model popup, one chip (plus Ctrl+Shift+M / Cmd+Shift+M to open the picker from anywhere in
// the session).

import { useEffect, useState } from "react";
import type { Agent } from "@bindings/Agent";
import { DetailDisclosure } from "../../ui/DetailDisclosure";
import { errorPresentation } from "../../lib/errors";
import { VendorMark } from "../../ui";
import { ChipMenu, type MenuItem } from "../../ui/Menu";
import { accountOf, effortOf, speedOf } from "../../lib/models";
import { speedKept } from "../../lib/modelSelection";
import { reasoningChoices, reasoningModels, reasoningText } from "../../lib/reasoning";
import { useModelMenuRows } from "../../ui/ModelChoices";
import { reasoningFooter } from "../../ui/ReasoningRows";
import { ModelChipLabel } from "../../ui/modelChipLabel";
import { usePlatform } from "../../platform";
import { shortcut, shortcutPlatform } from "../../lib/shortcuts";
import { useQuota } from "../../lib/quotaStore";
import { useModelPick } from "./useModelPick";

export function ModelEffortPicks({ agent, compact = false }: { agent: Agent; compact?: boolean }) {
  const { plugins, error, apply } = useModelPick(agent);
  const { layout, input } = usePlatform();
  const modelShortcut = layout !== "narrow" && input !== "touch" ? `（${shortcut(shortcutPlatform, "Ctrl+Shift+M")}）` : "";
  const [openSignal, setOpenSignal] = useState(0);
  const quota = useQuota();
  const account = accountOf(agent);
  const { nameOf, modelRow } = useModelMenuRows(quota.data?.accounts ?? []);
  const info = plugins?.find((p) => p.name === agent.plugin);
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

  const list = reasoningModels(agent.plugin, (agent.model && !models.includes(agent.model) ? [agent.model] : []).concat(models), agent.model);
  const rows = list.map((m) => modelRow({ plugin: agent.plugin, model: m, account }, m, agent.model === m, () => pickModel(m)));
  const favoriteRows = rows.filter((row) => row.starred).map((row) => ({ ...row, key: `fav/${row.key}` }));
  const modelItems: MenuItem[] = [
    ...(favoriteRows.length > 0 ? [
      { kind: "header", key: "h-fav", label: "常用模型" } satisfies MenuItem,
      ...favoriteRows,
      { kind: "header", key: "h-all", label: "全部模型" } satisfies MenuItem,
    ] : []),
    ...rows,
    { kind: "item", key: "", label: "插件默认", tip: "由 CLI 自己决定", on: !agent.model, onPick: () => pickModel(null) },
  ];

  const footer = reasoningFooter(choices, {
    model: agent.model,
    effort: activeEffort,
    speed,
    onEffort: (e) => void apply(agent.model, e),
    onSpeed: (v) => void apply(agent.model, undefined, v),
    onVariant: (m) => void apply(m, ""),
  });

  const modelLabel = agent.model
    ? nameOf({ plugin: agent.plugin, model: agent.model, account })
    : "插件默认";

  return (
    <>
      <ChipMenu
        className="chip-model"
        variant={compact ? "icon-only" : undefined}
        icon={<VendorMark plugin={agent.plugin} size={13} />}
        label={<ModelChipLabel name={modelLabel} reasoning={reasoning} />}
        title={`模型：${agent.model ?? "插件默认"}${reasoning ? ` · ${reasoning}` : ""} · 下一轮起生效${modelShortcut}`}
        items={modelItems}
        searchable
        footer={footer}
        openSignal={openSignal}
        up
      />
      {error && <ModelPickError error={error} />}
    </>
  );
}

function ModelPickError({ error }: { error: string }) {
  const { summary } = errorPresentation(error);
  return (
    <DetailDisclosure mode="sheet" triggerClassName="chip danger"
      summary="切换失败" label={summary === error ? "切换失败" : summary} detail={error} />
  );
}
