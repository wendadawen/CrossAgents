import type { PairingRecord } from "./types";

const PAIRING_KEY = "crossagents.mobile.pairing.v1";

export function loadPairing(): PairingRecord | null {
  try {
    const raw = localStorage.getItem(PAIRING_KEY);
    if (!raw) return null;
    return JSON.parse(raw) as PairingRecord;
  } catch {
    return null;
  }
}

export function savePairing(record: PairingRecord): void {
  try {
    localStorage.setItem(PAIRING_KEY, JSON.stringify(record));
  } catch {
    // ignore storage quota errors
  }
}

export function clearPairing(): void {
  try {
    localStorage.removeItem(PAIRING_KEY);
  } catch {
    // ignore
  }
}
