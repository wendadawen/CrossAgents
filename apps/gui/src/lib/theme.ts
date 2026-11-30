// The colour theme: follow the system, or always light / dark. Kept in localStorage
// `crossagents.theme` as `{ mode }`; applied as `<html data-theme="light | dark">`, and the
// colours themselves live in styles/tokens.css. Older saved values (paper / ink / font) are
// read and ignored.

import { useSyncExternalStore } from "react";
import { getBridge } from "../api";

export type Mode = "system" | "light" | "dark";
export type ThemeChoice = { mode: Mode };
export type Applied = "light" | "dark";

export const MODES: { key: Mode; label: string }[] = [
  { key: "system", label: "跟随系统" },
  { key: "light", label: "浅色" },
  { key: "dark", label: "深色" },
];

const KEY = "crossagents.theme";
const DEFAULT: ThemeChoice = { mode: "system" };
const listeners = new Set<() => void>();
let choice: ThemeChoice = load();
let started = false;

function load(): ThemeChoice {
  try {
    const saved = JSON.parse(localStorage.getItem(KEY) ?? "null");
    const mode = MODES.some((m) => m.key === saved?.mode) ? saved.mode : DEFAULT.mode;
    return { mode };
  } catch {
    return DEFAULT;
  }
}

const mediaDark = () => typeof matchMedia !== "undefined" && matchMedia("(prefers-color-scheme: dark)").matches;
let systemDark = mediaDark();
let syncSeq = 0;

/** What the choice shows right now. */
export function resolve(c: ThemeChoice, isSystemDark: boolean): Applied {
  return c.mode === "dark" || (c.mode === "system" && isSystemDark) ? "dark" : "light";
}

function paint(): Applied {
  const applied = resolve(choice, systemDark);
  const root = document.documentElement;
  root.dataset.theme = applied;
  // Leftovers of the old paper / ink / font choices.
  delete root.dataset.accent;
  delete root.dataset.font;
  return applied;
}

function apply() {
  const setWindowTheme = getBridge()?.setTheme;
  if (!setWindowTheme && choice.mode === "system") {
    systemDark = mediaDark();
  }
  const applied = paint();
  // The window frame follows (desktop shell); pass `dark: null` in "跟随系统" mode so the
  // native window resets its appearance override instead of trapping `prefers-color-scheme`.
  const css = getComputedStyle(document.documentElement);
  const seq = ++syncSeq;
  const result = setWindowTheme?.({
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
  window.addEventListener("storage", (e) => {
    if (e.key !== KEY) return;
    choice = load();
    apply();
    listeners.forEach((l) => l());
  });
}

export function setTheme(next: Partial<ThemeChoice>) {
  choice = { ...choice, ...next };
  try {
    localStorage.setItem(KEY, JSON.stringify(choice));
  } catch {
    // Lasts for this page only.
  }
  apply();
  listeners.forEach((l) => l());
}

export const useTheme = () =>
  useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => choice,
  );

export const useAppliedTheme = (): Applied =>
  useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => resolve(choice, systemDark),
  );
