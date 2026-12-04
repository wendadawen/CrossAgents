import type { RefObject } from "react";
import type { Agent } from "@bindings/Agent";
import type { DeliveryStatus } from "@bindings/DeliveryStatus";
import type { PluginInfo } from "@bindings/PluginInfo";
import { api } from "../../api";
import { vendorName } from "../../lib/brands";
import { prettyModel } from "../../lib/models";
import { shortcutPlatform } from "../../lib/shortcuts";
import { composerHint, composerPlaceholder } from "../../lib/steer";
import { displayName } from "../../lib/text";
import { goesByName } from "../../lib/workGroup";
import { useWorkGroupMembers } from "../../state/agents";
import { useHubData } from "../../state/hub";
import { mentionsFor, useMention } from "../../ui/MentionMenu";
import { useCompact } from "./useCompact";
import { useSlash, type SlashMenuGroup } from "./useSlash";

export function useComposerMenus(opts: {
  agent: Agent;
  mates: Agent[];
  plugins: PluginInfo[] | undefined;
  textareaRef: RefObject<HTMLTextAreaElement | null>;
  setDraft: (updater: string | ((prev: string) => string)) => void;
  delivery: DeliveryStatus;
  steer: boolean;
  canInterrupt: boolean;
  touch: boolean;
}) {
  const { agent, mates, plugins, textareaRef, setDraft, delivery, steer, canInterrupt, touch } = opts;
  const named = goesByName(agent, useWorkGroupMembers());
  const mention = useMention(
    textareaRef,
    setDraft,
    mentionsFor(mates, (plugins ?? []).filter((p) => p.models.length > 0)),
  );
  const compact = useCompact(agent);
  const agentCommands = useHubData(
    () => api.agentCommands(agent.id),
    [agent.id],
    (e) => (e.type === "agent.status_changed" && e.data.id === agent.id) || (e.type === "agent.updated" && e.data.agent.id === agent.id),
  );
  const groups: SlashMenuGroup[] = [
    {
      key: "crossagents",
      label: "CrossAgents 指令",
      commands: [
        {
          key: "compact",
          group: "crossagents",
          name: "compact",
          title: compact.busy ? "压缩中…" : "压缩上下文",
          blocked: compact.busy ? "正在压缩" : compact.blocked,
          run: () => void compact.compact(),
        },
      ],
    },
    {
      key: "agent",
      label: "agent 自带",
      note: agentCommands.error
        ? { text: `获取失败：${agentCommands.error}`, error: true }
        : agentCommands.data && !agentCommands.data.known
          ? { text: agentCommands.data.note ?? "这个驱动不报告自带指令" }
          : undefined,
      commands:
        agentCommands.error || !agentCommands.data?.known
          ? []
          : agentCommands.data.commands
              .filter((c) => c.name.toLowerCase() !== "compact")
              .map((c) => ({ key: `agent/${c.name}`, group: "agent", name: c.name, title: c.description ?? "", kind: c.kind })),
    },
  ];
  const slash = useSlash(textareaRef, setDraft, groups);
  const inputTitle = composerPlaceholder({
    name: named ? displayName(agent) : agent.model ? prettyModel(agent.model) : vendorName(agent.plugin),
    state: delivery.state,
    steer,
    platform: shortcutPlatform,
    touch,
  });
  const placeholder = {
    idle: "发消息…",
    starting: "准备中…",
    held: "等待接收…",
    turn: "消息排队…",
  }[delivery.state];
  const shortcutHint = composerHint({ state: delivery.state, steer, interrupt: canInterrupt, platform: shortcutPlatform, touch });

  return { mention, compact, slash, placeholder, inputTitle, shortcutHint };
}
