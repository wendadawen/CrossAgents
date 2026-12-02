// The colour theme and global font scale: follow the system or force light / dark, and pick
// one of 4 text scales. Kept in localStorage `crossagents.theme` as `{ mode, fontSize }`;
// applied as `<html data-theme="light | dark" data-font-size="sm | md | lg | xl">`, and the
// tokens themselves live in styles/tokens.css. Older saved values without `fontSize` default
// cleanly to `"md"`.

import { useSyncExternalStore } from "react";

export type Mode = "system" | "light" | "dark";
export type FontSize = "sm" | "md" | "lg" | "xl";
export type ThemeChoice = { mode: Mode; fontSize: FontSize };
export type Applied = "light" | "dark";

export const MODES: { key: Mode; label: string }[] = [
  { key: "system", label: "跟随系统" },
  { key: "light", label: "浅色" },
  { key: "dark", label: "深色" },
];

export const FONT_SIZES: { key: FontSize; label: string }[] = [
  { key: "sm", label: "小" },
  { key: "md", label: "标准" },
  { key: "lg", label: "大" },
  { key: "xl", label: "特大" },
];

const KEY = "crossagents.theme";
const DEFAULT: ThemeChoice = { mode: "system", fontSize: "md" };
const listeners = new Set<() => void>();
let choice: ThemeChoice = load();
let started = false;

export function parseTheme(raw: string | null): ThemeChoice {
  try {
    const saved = JSON.parse(raw ?? "null");
    const mode: Mode = MODES.some((m) => m.key === saved?.mode) ? saved.mode : DEFAULT.mode;
    const fontSize: FontSize = FONT_SIZES.some((f) => f.key === saved?.fontSize) ? saved.fontSize : DEFAULT.fontSize;
    return { mode, fontSize };
  } catch {
    return DEFAULT;
  }
}

function load(): ThemeChoice {
  try {
    return parseTheme(localStorage.getItem(KEY));
  } catch {
    return DEFAULT;
  }
}

const mediaDark = () => typeof matchMedia !== "undefined" && matchMedia("(prefers-color-scheme: dark)").matches;
let systemDark = mediaDark();
let syncSeq = 0;

/** What the choice shows right now. */
export function resolve(c: Pick<ThemeChoice, "mode">, isSystemDark: boolean): Applied {
  return c.mode === "dark" || (c.mode === "system" && isSystemDark) ? "dark" : "light";
}

function paint(): Applied {
  const applied = resolve(choice, systemDark);
  if (typeof document !== "undefined") {
    const root = document.documentElement;
    root.dataset.theme = applied;
    root.dataset.fontSize = choice.fontSize;
    // Leftovers of the old paper / ink / font choices.
    delete root.dataset.accent;
    delete root.dataset.font;
  }
  return applied;
}

function apply() {
  const setWindowTheme = typeof window !== "undefined" ? window.crossagents?.setTheme : undefined;
  if (!setWindowTheme && choice.mode === "system") {
    systemDark = mediaDark();
  }
  const applied = paint();
  if (!setWindowTheme || typeof document === "undefined" || typeof getComputedStyle === "undefined") return;
  // The window frame follows (desktop shell); pass `dark: null` in "跟随系统" mode so the
  // native window resets its appearance override instead of trapping `prefers-color-scheme`.
  const css = getComputedStyle(document.documentElement);
  const seq = ++syncSeq;
  const result = setWindowTheme({
    dark: choice.mode === "system" ? null : applied === "dark",
    background: css.getPropertyValue("--color-canvas").trim(),
    foreground: css.getPropertyValue("--color-text").trim(),
  });
  if (result && typeof result.then === "function") {
    void result
      .then((actualDark) => {
        if (seq !== syncSeq || choice.mode !== "system") return;
        if (actualDark !== systemDark) {
          systemDark = actualDark;
          paint();
          listeners.forEach((l) => l());
        }
      })
      .catch(console.warn);
  }
}

/** Applies the saved theme and follows the system's while the choice is "跟随系统". */
export function startTheme() {
  if (started) return;
  started = true;
  apply();
  if (typeof matchMedia !== "undefined") {
    matchMedia("(prefers-color-scheme: dark)").addEventListener?.("change", (event) => {
      if (choice.mode !== "system") return;
      systemDark = event.matches;
      paint();
      listeners.forEach((l) => l());
    });
  }
  // Another window of the app (or the mock preview's frame) changed it.
  if (typeof window !== "undefined") {
    window.addEventListener("storage", (e) => {
      if (e.key !== KEY) return;
      choice = load();
      apply();
      listeners.forEach((l) => l());
    });
  }
}

export function setTheme(next: Partial<ThemeChoice>) {
  const mode = next.mode && MODES.some((m) => m.key === next.mode) ? next.mode : choice.mode;
  const fontSize = next.fontSize && FONT_SIZES.some((f) => f.key === next.fontSize) ? next.fontSize : choice.fontSize;
  choice = { mode, fontSize };
  try {
    localStorage.setItem(KEY, JSON.stringify(choice));
  } catch {
    // Lasts for this page only.
  }
  apply();
  listeners.forEach((l) => l());
}

function subscribeTheme(listener: () => void) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

function getThemeSnapshot(): ThemeChoice {
  return choice;
}

export const useTheme = () => useSyncExternalStore(subscribeTheme, getThemeSnapshot);
