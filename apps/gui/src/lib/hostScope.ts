// Minimal HostScope boundary: every host-scoped store registers here instead of
// cross-importing siblings or leaking ambient localStorage keys across hosts.

export type HostScopeHandler = {
  onSwitch?: (prevHostId: string | undefined, nextHostId: string) => void;
  onRemoved?: (hostId: string) => void;
};

let activeHostId = "";
let hasNotified = false;
const knownHostIds = new Set<string>();
const handlers = new Set<HostScopeHandler>();

export function getActiveHostScopeId(): string {
  return activeHostId;
}

export function scopedStorageKey(baseKey: string, hostId?: string): string {
  const id = (hostId ?? activeHostId).trim();
  if (!id) return baseKey;
  return `${baseKey}@${id}`;
}

/**
 * Work started before the first host identity arrives carries the empty scope. It belongs to the
 * host that scope turns out to be, so it moves there instead of staying under a key nobody reads.
 */
export function adoptUnscoped<T extends { hostId: string }>(items: readonly T[], hostId: string): T[] {
  return items.map((x) => (x.hostId === "" ? { ...x, hostId } : x));
}

export function registerHostScoped(handler: HostScopeHandler): () => void {
  handlers.add(handler);
  return () => {
    handlers.delete(handler);
  };
}

export function notifyHostScopeChange(nextHostId: string, validHostIds?: readonly string[]): void {
  const next = nextHostId.trim() || "unpaired";
  const prev = hasNotified ? activeHostId : undefined;
  const switched = prev !== undefined ? prev !== next : next !== activeHostId;

  const removed: string[] = [];
  if (validHostIds !== undefined) {
    const valid = new Set(validHostIds.map((id) => id.trim()).filter(Boolean));
    for (const known of [...knownHostIds]) {
      if (known !== "unpaired" && !valid.has(known)) {
        knownHostIds.delete(known);
        removed.push(known);
      }
    }
    if (prev && prev !== "unpaired" && !valid.has(prev) && !removed.includes(prev)) {
      removed.push(prev);
    }
    for (const id of valid) {
      if (id !== "unpaired") knownHostIds.add(id);
    }
  }

  activeHostId = next;
  hasNotified = true;
  if (next !== "unpaired") knownHostIds.add(next);

  for (const hostId of removed) {
    for (const h of [...handlers]) {
      try {
        h.onRemoved?.(hostId);
      } catch {
        // Keep other host-scoped stores isolated from listener errors.
      }
    }
  }

  if (switched) {
    for (const h of [...handlers]) {
      try {
        h.onSwitch?.(prev, next);
      } catch {
        // Keep other host-scoped stores isolated from listener errors.
      }
    }
  }
}

export function resetHostScopeForTests(clearHandlers = false): void {
  activeHostId = "";
  hasNotified = false;
  knownHostIds.clear();
  if (clearHandlers) handlers.clear();
}
