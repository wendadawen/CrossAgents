import styles from "./modelChipLabel.module.css";

/** What a model chip says: the model's name, then what it is set to ("High · Fast"). */
export function ModelChipLabel({ name, reasoning }: { name: string; reasoning?: string }) {
  return (
    <span className={styles.label}>
      <span className={styles.name}>{name}</span>
      {reasoning && <span className={styles.reasoning}>· {reasoning}</span>}
    </span>
  );
}
