const listeners = new Set<() => void>();

export function activityChanged() {
  listeners.forEach((listener) => listener());
}

export function subscribeActivity(listener: () => void) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}
