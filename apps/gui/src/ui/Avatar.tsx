import styles from "./Avatar.module.css";

export type AvatarProps = {
  /** Name the initial is taken from. */
  name: string;
  size?: 20 | 28;
};

/** First letter (or first character of a Chinese name), upper-cased. */
export function initialOf(name: string): string {
  const first = Array.from(name.trim())[0];
  return first ? first.toUpperCase() : "?";
}

export function Avatar({ name, size = 28 }: AvatarProps) {
  return (
    <span className={`${styles.avatar} ${size === 20 ? styles.sm : styles.md}`} role="img" aria-label={name}>
      {initialOf(name)}
    </span>
  );
}
