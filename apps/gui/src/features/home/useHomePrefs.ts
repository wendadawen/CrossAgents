import { useEffect, useState } from "react";
import type { Preset } from "../../lib/policy";
import { parseTeam, type Choice, type Member } from "../../lib/team";
import { asLead, HOME_STORAGE_KEYS, isMode, isPreset, type Lead, type Mode } from "./model";

function load<T>(key: string, fallback: T, ok: (v: unknown) => boolean): T {
  try {
    const v: unknown = JSON.parse(localStorage.getItem(key) ?? "null");
    return ok(v) ? (v as T) : fallback;
  } catch {
    return fallback;
  }
}

function save(key: string, value: unknown) {
  try {
    localStorage.setItem(key, JSON.stringify(value));
  } catch {
    // Not remembered; fine.
  }
}

export function useHomePrefs(isRemoteNode: boolean) {
  const [mode, setModeState] = useState<Mode>(() => load<Mode>(HOME_STORAGE_KEYS.mode, "chat", isMode));
  const setMode = (m: Mode) => {
    if (isRemoteNode && m === "run") return;
    setModeState(m);
    save(HOME_STORAGE_KEYS.mode, m);
  };
  useEffect(() => {
    if (isRemoteNode && mode === "run") setModeState("chat");
  }, [isRemoteNode, mode]);

  // 文件 → 新建 Chat / 新建 Work while this page is open (menubar.tsx `startNew`).
  useEffect(() => {
    const onMode = (e: Event) => {
      const m = (e as CustomEvent<unknown>).detail;
      if (isMode(m) && !(isRemoteNode && m === "run")) setModeState(m);
    };
    window.addEventListener("crossagents:mode", onMode);
    return () => window.removeEventListener("crossagents:mode", onMode);
  }, [isRemoteNode]);

  const [chatPick, setChatPickState] = useState<Choice | undefined>(() =>
    load(HOME_STORAGE_KEYS.chatModel, undefined, (v) => !!v && typeof v === "object"),
  );
  const setChatPick = (c: Choice) => {
    setChatPickState(c);
    save(HOME_STORAGE_KEYS.chatModel, c);
  };

  const [picked, setPicked] = useState<Lead | undefined>(() =>
    asLead(load<unknown>(HOME_STORAGE_KEYS.lead, undefined, () => true)),
  );
  const chooseLead = (nextLead: Lead) => {
    setPicked(nextLead);
    save(HOME_STORAGE_KEYS.lead, nextLead);
  };

  const [effortPick, setEffortState] = useState<string>(() =>
    load(HOME_STORAGE_KEYS.effort, "", (v) => typeof v === "string"),
  );
  const setEffort = (e: string) => {
    setEffortState(e);
    save(HOME_STORAGE_KEYS.effort, e);
  };

  const [speedPick, setSpeedState] = useState<string>(() =>
    load(HOME_STORAGE_KEYS.speed, "", (v) => typeof v === "string"),
  );
  const setSpeed = (v: string) => {
    setSpeedState(v);
    save(HOME_STORAGE_KEYS.speed, v);
  };

  const [preset, setPresetState] = useState<Preset>(() => load<Preset>(HOME_STORAGE_KEYS.preset, "manual", isPreset));
  const setPreset = (p: Preset) => {
    setPresetState(p);
    save(HOME_STORAGE_KEYS.preset, p);
  };

  const [teamPick, setTeamPick] = useState<Member[] | undefined>(() =>
    parseTeam(load<unknown>(HOME_STORAGE_KEYS.team, undefined, () => true)),
  );
  const setTeam = (next: Member[]) => {
    setTeamPick(next);
    save(HOME_STORAGE_KEYS.team, next);
  };

  const [modelOpenSignal, setModelOpenSignal] = useState(0);
  useEffect(() => {
    const onShortcut = (e: globalThis.KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.key.toLowerCase() === "m") {
        e.preventDefault();
        setModelOpenSignal((n) => n + 1);
      }
    };
    window.addEventListener("keydown", onShortcut);
    return () => window.removeEventListener("keydown", onShortcut);
  }, []);

  return {
    mode,
    setMode,
    chatPick,
    setChatPick,
    picked,
    chooseLead,
    effortPick,
    setEffort,
    speedPick,
    setSpeed,
    preset,
    setPreset,
    teamPick,
    setTeam,
    modelOpenSignal,
    openModelMenu: () => setModelOpenSignal((n) => n + 1),
  };
}
