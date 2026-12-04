// The proxy chooser in 设置 → 网络: a select-like button that opens a list (a bottom sheet on a
// phone, a small dialog on a desktop). Every choice is one line: region code, name, latency.
// No IP, no proxy address, no user name or host: the caller passes names that carry none.

import { useRef, useState } from "react";
import { Check, ChevronDown } from "lucide-react";
import { AdaptiveSheet } from "./AdaptiveSheet";

export type ProxyChoice = {
  /** `""` for the follow-the-default choice. */
  value: string;
  name: string;
  /** Two-letter region code, when the exit was measured. */
  region?: string;
  latencyMs?: number;
  /** The probe did not answer through it. */
  dead?: boolean;
  /** A mainland exit: the region tag says so in its colour. */
  cn?: boolean;
};

function Line({ choice }: { choice: ProxyChoice }) {
  return (
    <>
      <span className={`net-region${choice.cn ? " cn" : ""}${choice.region ? "" : " none"}`}>{choice.region ?? "—"}</span>
      <span className="net-choice-name">{choice.name}</span>
      {choice.dead ? (
        <span className="net-choice-ms bad">不通</span>
      ) : (
        choice.latencyMs != null && <span className="net-choice-ms">{choice.latencyMs}ms</span>
      )}
    </>
  );
}

export function ProxyPicker({
  value,
  choices,
  onChange,
  disabled,
  label,
}: {
  value: string;
  choices: ProxyChoice[];
  onChange: (next: string) => void;
  disabled?: boolean;
  /** What is being chosen (默认出口, 某账号的出口): the button's name and the sheet's title. */
  label: string;
}) {
  const [open, setOpen] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  const current = choices.find((c) => c.value.toLowerCase() === value.toLowerCase()) ?? choices[0];
  return (
    <>
      <button
        ref={trigger}
        type="button"
        className="net-pick"
        aria-label={label}
        aria-haspopup="listbox"
        aria-expanded={open}
        disabled={disabled}
        onClick={() => setOpen(true)}
      >
        {current && <Line choice={current} />}
        <ChevronDown size={14} className="net-pick-chev" aria-hidden="true" />
      </button>
      <AdaptiveSheet open={open} title={label} onClose={() => setOpen(false)} className="net-sheet" returnFocusRef={trigger}>
        <div className="net-choices" role="listbox" aria-label={label}>
          {choices.map((c) => {
            const on = c === current;
            return (
              <button
                key={c.value || "follow"}
                type="button"
                role="option"
                aria-selected={on}
                className={`net-choice${on ? " on" : ""}`}
                onClick={() => {
                  setOpen(false);
                  if (!on) onChange(c.value);
                }}
              >
                <Line choice={c} />
                <span className="net-choice-check" aria-hidden="true">{on && <Check size={15} />}</span>
              </button>
            );
          })}
        </div>
      </AdaptiveSheet>
    </>
  );
}
