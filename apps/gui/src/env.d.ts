// Build-time constants (vite.config.ts `define`).

/** True only in `npm run preview:mock`; other builds drop everything behind it. */
declare const __MOCK__: boolean;
/** Build target platform shell ("desktop" | "android" | "web"). */
declare const __TARGET__: "desktop" | "android" | "web";
/** What the page was built from: package version, git commit, and whether it is the dev server. */
declare const __BUILD__: { version: string; commit?: string; dev: boolean };

/** Vite gives an imported image as its URL. */
declare module "*.svg" {
  const url: string;
  export default url;
}

/** Typed CSS module class name mappings. */
declare module "*.module.css" {
  const classes: Record<string, string>;
  export default classes;
}

/** Side-effect CSS imports (e.g. lazy-loaded KaTeX stylesheet). */
declare module "*.css";
