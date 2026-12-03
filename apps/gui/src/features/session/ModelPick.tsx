// Model, reasoning effort and speed in a conversation's composer: switch any of them between
// turns, with favorite models hoisted to the top and the Effort and Speed rows docked inside the
// model popup, one chip (plus Ctrl+Shift+M / Cmd+Shift+M to open the picker from anywhere in
// the session).

import { useEffect, useState } from "react";
import type { Agent } from "@bindings/Agent";
import { VendorMark } from "../../ui";
import { ChipMenu, type MenuItem } from "../../ui/Menu";
import { favoriteKey, toggleFavorite, useModelFavorites } from "../../lib/modelFavorites";
import { accountOf, effortOf, prettyModel, speedOf } from "../../lib/models";
import { speedKept, speedsOf } from "../../lib/modelSelection";
import { modelDisplay } from "../../lib/modelDisplay";
import { cursorMode, reasoningChoices, reasoningModels, reasoningText, usesVariantReasoning } from "../../lib/reasoning";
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
  const favorites = useModelFavorites();
  const quota = useQuota();
  const account = accountOf(agent);
  const display = (m: string) => modelDisplay(agent.plugin, m, quota.data?.accounts ?? [], account);
  const info = plugins?.find((p) => p.name === agent.plugin);
  const models = info?.models ?? [];
  const variantPlugin = usesVariantReasoning(agent.plugin);
  // A model the CLI reports levels for takes exactly those, which may be none at all; one it
  // does not name takes the plugin's list. Speed tiers come the same way, per model.
  const choices = reasoningChoices(info, agent.model);
  const effort = effortOf(agent.config);
  const activeEffort = effort && choices.levels.some((l) => l.value === effort) ? effort : "";
  const speed = speedKept(choices.speeds, speedOf(agent.config));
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
    const clearSpeed = speedOf(agent.config) && !speedsOf(info, m).some((s) => s.id === speedOf(agent.config)) ? "" : undefined;
    void apply(m, clearEffort, clearSpeed);
  };

  const list = reasoningModels(agent.plugin, (agent.model && !models.includes(agent.model) ? [agent.model] : []).concat(models), agent.model);
  const toItem = (m: string, prefix = ""): MenuItem => {
    const fkey = favoriteKey(agent.plugin, m, account);
    return {
      kind: "item",
      key: `${prefix}${m}`,
      label: variantPlugin ? prettyModel(cursorMode(m).base) : display(m).label,
      metadata: { text: m },
      searchText: display(m).description ?? undefined,
      icon: <VendorMark plugin={agent.plugin} size={14} />,
      on: agent.model === m,
      starred: favorites.has(fkey),
      onToggleStar: () => toggleFavorite(fkey),
      onPick: () => pickModel(m),
    };
  };
  const favModels = list.filter((m) => favorites.has(favoriteKey(agent.plugin, m, account)));
  const modelItems: MenuItem[] = [
    ...(favModels.length > 0 ? [{ kind: "header", key: "h-fav", label: "常用模型" } satisfies MenuItem, ...favModels.map((m) => toItem(m, "fav/"))] : []),
    ...(favModels.length > 0 ? [{ kind: "header", key: "h-all", label: "全部模型" } satisfies MenuItem] : []),
    ...list.map((m) => toItem(m)),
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
    ? variantPlugin
      ? prettyModel(cursorMode(agent.model).base)
      : display(agent.model).label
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
      {error && (
        <span className="chip danger" title={error}>
          切换失败
        </span>
      )}
    </>
  );
}
