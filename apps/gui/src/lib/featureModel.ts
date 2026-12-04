// Pure hub feature-gate and 403 refusal classification helpers.

export const FEATURES = ["work", "apply", "devices", "link"] as const;
export type Feature = (typeof FEATURES)[number];

const FEATURE_LABELS: Record<Feature, string> = {
  work: "团队",
  apply: "应用到原目录",
  devices: "设备",
  link: "内置打洞",
};

const OPERATIONS = ["devices.revoke", "agent.settings", "work.team_permission", "repos.init"] as const;
export type Operation = (typeof OPERATIONS)[number];
type RefusalKey = Feature | Operation;

export type FeatureState = {
  /** The hub has answered `/v1/info` since the page opened. */
  known: boolean;
  /** The features the hub listed. */
  listed: readonly Feature[];
  /** The hub's message for a 403, by feature or operation. */
  refused: Readonly<Partial<Record<RefusalKey, string>>>;
};

type FeatureSupport = {
  known: boolean;
  show: boolean;
  disabled: boolean;
  reason?: string;
};

type OperationSupport = { refused: boolean; reason?: string };

export const INITIAL: FeatureState = { known: false, listed: [], refused: {} };

/** The feature an API path belongs to; `undefined` for what every hub has. */
export function featureOf(path: string): Feature | undefined {
  const p = path.split("?")[0];
  if (/^\/v1\/works?(?:\/|$)/.test(p)) return "work";
  if (/^\/v1\/runs\/[^/]+\/(?:apply|integration)$/.test(p)) return "apply";
  if (/^\/v1\/devices(?:\/|$)/.test(p)) return "devices";
  return undefined;
}

/**
 * What a refused request is about. One operation inside a page is kept apart from the page
 * itself, so a revoke that needs admin leaves the device list readable and only greys its own
 * button (#retier: agent settings and `repos/init` are admin too).
 */
export function operationOf(method: string, path: string): RefusalKey | undefined {
  const p = path.split("?")[0];
  if (method === "DELETE" && /^\/v1\/devices\/[^/]+$/.test(p)) return "devices.revoke";
  if (method === "POST" && /^\/v1\/devices\/[^/]+\/(level|name)$/.test(p)) return "devices.revoke";
  if (method === "POST" && p === "/v1/hub/name") return "devices.revoke";
  if (method === "POST" && /^\/v1\/agents\/[^/]+\/settings$/.test(p)) return "agent.settings";
  if (method === "PUT" && /^\/v1\/works\/[^/]+\/team-permission$/.test(p)) return "work.team_permission";
  if (method === "POST" && p === "/v1/repos/init") return "repos.init";
  return featureOf(p);
}

/** What the hub has: its list. */
export const offeredOf = (state: FeatureState): readonly Feature[] => state.listed;

/** What an entry for `feature` should do in `state`. */
export function supportOf(state: FeatureState, feature: Feature): FeatureSupport {
  const known = state.known;
  if (!offeredOf(state).includes(feature)) return { known, show: false, disabled: false };
  const reason = state.refused[feature];
  return reason ? { known, show: true, disabled: true, reason } : { known, show: true, disabled: false };
}

/** The entries this hub leaves out, for the sidebar's explanation: empty when it has them all. */
export function hiddenByHub(state: FeatureState): Feature[] {
  if (!state.known) return [];
  const offered = offeredOf(state);
  return FEATURES.filter((f) => !offered.includes(f));
}

/**
 * What the sidebar's version tooltip says about the entries this hub leaves out: the reason
 * they are hidden. Empty when nothing is hidden, or before the hub has answered.
 */
export function missingText(state: FeatureState): string {
  const hidden = hiddenByHub(state);
  if (!hidden.length) return "";
  const names = hidden.map((f) => FEATURE_LABELS[f]).join("、");
  return `这个 hub 没有这些功能：${names}`;
}

export function operationSupport(state: FeatureState, operation: Operation): OperationSupport {
  const reason = state.refused[operation];
  return reason ? { refused: true, reason } : { refused: false };
}
