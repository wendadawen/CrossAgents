// Model, reasoning effort and speed in a conversation's composer: switch any of them between
// turns, with favorite models hoisted to the top and the Effort and Speed rows docked inside the
// model popup, one chip (plus Ctrl+Shift+M / Cmd+Shift+M to open the picker from anywhere in
// the session).

import type { Agent } from "@bindings/Agent";
import { DetailDisclosure } from "../../ui/DetailDisclosure";
import { errorPresentation } from "../../lib/errors";
import { VendorMark } from "../../ui";
import { ChipMenu, type MenuItem } from "../../ui/Menu";
import { accountOf } from "../../lib/models";
import { reasoningModels } from "../../lib/reasoning";
import { useModelMenuRows } from "../../ui/ModelChoices";
import { reasoningFooter } from "../../ui/ReasoningRows";
import { ModelChipLabel } from "../../ui/modelChipLabel";
import { useQuota } from "../../lib/quotaStore";
import { useModelPick } from "./useModelPick";

export function ModelEffortPicks({ agent, compact = false }: { agent: Agent; compact?: boolean }) {
  const { error, apply, pickModel, models, choices, activeEffort, speed, reasoning, modelShortcut, openSignal } = useModelPick(agent);
  const quota = useQuota();
  const account = accountOf(agent);
  const { nameOf, modelRow } = useModelMenuRows(quota.data?.accounts ?? []);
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
