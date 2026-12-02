import type { ReactNode } from "react";
import type { State } from "../lib/taskState";
import "./RunWidgets.module.css";

/** A state as glyph + word; a moving one breathes. */
export function StateWord({ state, children }: { state: State; children?: ReactNode }) {
  return (
    <span className={`state ${state.tone}`}>
      <span className={`glyph ${state.live ? "live" : ""}`} aria-hidden="true">
        {state.glyph}
      </span>
      {state.word}
      {children}
    </span>
  );
}
