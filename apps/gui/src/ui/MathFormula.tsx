// Renders LaTeX math via KaTeX, lazy-loaded on first formula so non-math views pay zero bundle cost.
import { memo, useEffect, useMemo, useState } from "react";
import styles from "./Prose.module.css";

type KatexApi = typeof import("katex").default;

let katexLoaded: KatexApi | undefined;
let katexLoading: Promise<KatexApi> | undefined;

function ensureKatex(): Promise<KatexApi> {
  if (katexLoaded) return Promise.resolve(katexLoaded);
  katexLoading ??= Promise.all([import("katex"), import("katex/dist/katex.min.css")]).then(([mod]) => {
    katexLoaded = mod.default;
    return katexLoaded;
  });
  return katexLoading;
}

export const MathFormula = memo(function MathFormula({ text, display }: { text: string; display: boolean }) {
  const [katex, setKatex] = useState<KatexApi | undefined>(() => katexLoaded);

  useEffect(() => {
    if (katex) return;
    let active = true;
    void ensureKatex().then(
      (api) => {
        if (active) setKatex(api);
      },
      () => {},
    );
    return () => {
      active = false;
    };
  }, [katex]);

  const html = useMemo(() => {
    if (!katex || !text) return undefined;
    try {
      return katex.renderToString(text, {
        displayMode: display,
        throwOnError: false,
        strict: false,
        trust: false,
      });
    } catch {
      return undefined;
    }
  }, [katex, text, display]);

  if (!html) {
    return display ? <pre className={styles.mathFallback}>{text}</pre> : <code className={styles.mathFallbackInline}>{text}</code>;
  }

  return display ? (
    <div className={styles.mathBlock} dangerouslySetInnerHTML={{ __html: html }} />
  ) : (
    <span className={styles.mathInline} dangerouslySetInnerHTML={{ __html: html }} />
  );
});
