import type { TranscriptItem } from "@bindings/TranscriptItem";
import { isModerationError } from "../../lib/moderation";
import { beyondFirstLine, firstLine } from "../../lib/text";
import { actionOf } from "../../lib/workGroups";
import { Icon, OneLine } from "../../ui";
import { AgentText } from "../../views/SessionMessage";
import { SteerItem } from "../../views/SessionSteer";
import { ActionCard } from "./ActionCard";

export function TurnItem({ item }: { item: TranscriptItem }) {
  const action = actionOf(item);
  if (action && item.type === "tool_call") return <ActionCard action={action} call={item} />;
  switch (item.type) {
    case "output":
      return <AgentText text={item.text} />;
    case "error":
      if (isModerationError(item.message)) {
        return (
          <OneLine tone="warn" icon={<Icon name="info" size={13} />} title="上下文已被污染" summary={firstLine(item.message)}>
            <div className="moderation-why-text">
              <p>
                网关的内容审查拦下了这一轮：它扫的是整段上下文，不只是你最后那句话。触发的内容还在历史里，原样重试只会再烧一次
                token。
              </p>
              <p>可以新开一个会话，或先把历史压缩成摘要再继续；仍然要发也可以，只是很可能再被拒一次。</p>
              <pre className="moderation-raw">{item.message}</pre>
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
