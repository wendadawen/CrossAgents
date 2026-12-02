// The page's copy of what the hub supports, updated by api.ts and hostScope.ts.
import { useSyncExternalStore } from "react";
import {
  FEATURES,
  INITIAL,
  offeredOf,
  operationOf,
  operationSupport,
  supportOf,
  type Feature,
  type FeatureState,
  type Operation,
} from "./featureModel.ts";
import { registerHostScoped } from "./hostScope.ts";

const isFeature = (key: Feature | Operation): key is Feature => (FEATURES as readonly string[]).includes(key);

let state: FeatureState = INITIAL;
/** Bumped on every change; `useSyncExternalStore` reads it as the snapshot. */
let revision = 0;
const listeners = new Set<() => void>();

function publish(next: FeatureState) {
  state = next;
  revision += 1;
  listeners.forEach((l) => l());
}

/**
 * `/v1/info` answered with its feature list. Called when a connection comes up, so it also
 * drops what an earlier connection refused.
 */
export function noteHub(features: readonly string[]) {
  publish({ known: true, listed: FEATURES.filter((f) => features.includes(f)), refused: {} });
}

/** A request answered 403: grey its entry (or its one operation), keeping the hub's message. */
export function noteForbidden(method: string, path: string, message: string) {
  const key = operationOf(method, path);
  if (!key) return;
  // A feature the hub does not list is hidden anyway, so its refusal changes nothing.
  if (isFeature(key) && !offeredOf(state).includes(key)) return;
  if (state.refused[key] === message) return;
  publish({ ...state, refused: { ...state.refused, [key]: message } });
}

/** Forgets cached 403 refusals (for instance after this device is promoted to admin). */
export function clearRefusals() {
  if (Object.keys(state.refused).length === 0) return;
  publish({ ...state, refused: {} });
}

/** Forgets what the hub said, as when the page starts over. */
export function forgetHub() {
  publish(INITIAL);
}

registerHostScoped({
  onSwitch: forgetHub,
});

/** The state as it is now, for tests and for `preview:mock` checks. */
export function currentState(): FeatureState {
  return state;
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/** What an entry for `feature` should do now; re-renders when the hub's answer changes. */
export function useFeatureSupport(feature: Feature) {
  useSyncExternalStore(subscribe, () => revision);
  return supportOf(state, feature);
}

/** One request inside a page (设备 revoke, agent settings…), greyed after a 403 of its own. */
export function useOperation(operation: Operation) {
  useSyncExternalStore(subscribe, () => revision);
  return operationSupport(state, operation);
}
