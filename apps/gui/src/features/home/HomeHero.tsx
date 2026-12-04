import styles from "./Home.module.css";

export type HomeHeroProps = {
  greeting: string;
};

export function HomeHero({ greeting }: HomeHeroProps) {
  return (
    <header className={styles.hero}>
      <h1 className={`ca-home-title ${styles.greeting}`}>{greeting}</h1>
    </header>
  );
}
