import { memo, useCallback } from "react";
import { useClockText } from "../../lib/clock";
import { full, messageWhen } from "../../lib/time";
import styles from "./MessageTimestamp.module.css";

export const MessageTimestamp = memo(function MessageTimestamp({
  at,
  kind,
}: {
  at: string;
  kind: "sent" | "received" | "read" | "reported" | "completed";
}) {
  const select = useCallback((now: number) => messageWhen(at, new Date(now)), [at]);
  const label = useClockText(select);
  const exact = full(at);
  const prefix = { sent: "发送于", received: "接收于", read: "读取于", reported: "记录于", completed: "完成于" }[kind];
  return (
    <time
      className={`${styles.time} ${kind === "sent" ? styles.sent : styles.completed}`}
      dateTime={at}
      data-message-time={kind}
      title={exact}
      aria-label={`${prefix} ${label}，${exact}`}
    >
      {label}
    </time>
  );
});
