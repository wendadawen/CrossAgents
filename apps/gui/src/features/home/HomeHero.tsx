import { BrandMark } from "../../components";
import styles from "./Home.module.css";

export type HomeHeroProps = {
  greeting: string;
};

export function HomeHero({ greeting }: HomeHeroProps) {
  return (
    <header className={styles.hero}>
      <div className={styles.brandRow}>
        <BrandMark size={22} />
        <span className={styles.wordmark}>CrossAgents</span>
      </div>
      <h1 className={`ca-home-title ${styles.greeting}`}>{greeting}</h1>
    </header>
  );
}
