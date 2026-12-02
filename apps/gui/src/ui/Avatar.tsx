import type { Agent } from "@bindings/Agent";
import { colorOf, displayName, hueOf, type AvatarColor } from "../lib/text";
import styles from "./Avatar.module.css";

export type AvatarSize = 16 | 18 | 20 | 28;

export type AvatarProps = (
  | { /** Name the initial and tint are taken from. */ name: string; agent?: never }
  | { /** Agent whose display name and id tint are shown. */ agent: Agent; name?: never }
) & {
  size?: AvatarSize;
};

const SIZE_CLASS: Record<AvatarSize, string> = {
  16: styles.s16,
  18: styles.s18,
  20: styles.s20,
  28: styles.s28,
};

const TONE_CLASS: Record<AvatarColor, string> = {
  indigo: styles.indigo,
  violet: styles.violet,
  rose: styles.rose,
  amber: styles.amber,
  emerald: styles.emerald,
  teal: styles.teal,
  sky: styles.sky,
  slate: styles.slate,
};

/** First letter (or first character of a Chinese name), upper-cased. */
export function initialOf(name: string): string {
  const first = Array.from(name.trim())[0];
  return first ? first.toUpperCase() : "?";
}

/** Single canonical Avatar primitive with deterministic subtle tint by agent id or name. */
export function Avatar({ name, agent, size = 28 }: AvatarProps) {
  const label = agent ? displayName(agent) : name;
  const hue: AvatarColor = agent ? colorOf(agent) : name.trim() ? hueOf(name) : "slate";
  return (
    <span
      className={`${styles.avatar} ${SIZE_CLASS[size]} ${TONE_CLASS[hue]}`}
      role={agent ? undefined : "img"}
      aria-label={agent ? undefined : name}
      aria-hidden={agent ? true : undefined}
    >
      {initialOf(label)}
    </span>
  );
}
