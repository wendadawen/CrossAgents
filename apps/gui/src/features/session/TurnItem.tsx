import type { TranscriptItem } from "@bindings/TranscriptItem";
import { isModerationError } from "../../lib/moderation";
import { beyondFirstLine, firstLine } from "../../lib/text";
import { actionOf } from "../../lib/workGroups";
import { Icon, OneLine } from "../../ui";
import { AgentText } from "./SessionMessage";
import { SteerItem } from "./SessionSteer";
import { ActionCard } from "./ActionCard";
import s from "./SessionModeration.module.css";

export function TurnItem({ item, streaming = false }: { item: TranscriptItem; streaming?: boolean }) {
  const action = actionOf(item);
  if (action && item.type === "tool_call") return <ActionCard action={action} call={item} />;
  switch (item.type) {
    case "output":
      return <AgentText text={item.text} streaming={streaming} />;
    case "error":
      if (isModerationError(item.message)) {
        return (
          <OneLine tone="warn" icon={<Icon name="info" size={13} />} title="上下文已被污染" summary={firstLine(item.message)}>
            <div className={s.whyText}>
              <p>
                网关的内容审查拦截了当前请求：审查范围为整段上下文，而非最后一条消息。触发内容仍在历史中，原样重试仍会消耗
                token。
              </p>
              <p>可以新开一个会话，或先把历史压缩成摘要再继续；仍然要发也可以，只是很可能再被拒一次。</p>
              <pre className={s.raw}>{item.message}</pre>
            </div>
          </OneLine>
        );
      }
      return (
        <OneLine tone="danger" icon={<Icon name="close" size={13} />} title="报错" summary={firstLine(item.message)}>
          {beyondFirstLine(item.message)}
        </OneLine>
      );
    case "warning":
      return (
        <OneLine tone="warn" icon={<Icon name="info" size={13} />} title="警告" summary={firstLine(item.message)}>
          {beyondFirstLine(item.message)}
        </OneLine>
      );
    default:
      return <SteerItem item={item} />;
  }
}
