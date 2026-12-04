import { memo, useCallback } from "react";
import { useClockText } from "../../lib/clock";
import { full, messageWhen } from "../../lib/time";
import styles from "./MessageTimestamp.module.css";

export const MessageTimestamp = memo(function MessageTimestamp({
  at,
  kind,
}: {
  at: string;
  kind: "sent" | "completed";
}) {
  const select = useCallback((now: number) => messageWhen(at, new Date(now)), [at]);
  const label = useClockText(select);
  const exact = full(at);
  return (
    <time
      className={`${styles.time} ${kind === "sent" ? styles.sent : styles.completed}`}
      dateTime={at}
      data-message-time={kind}
      title={exact}
      aria-label={`${kind === "sent" ? "发送于" : "完成于"} ${label}，${exact}`}
    >
      {label}
    </time>
  );
});
