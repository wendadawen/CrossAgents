import { useHubInfo } from "../hub";
import { activeHostOfConnection } from "./hosts";
import { useConnectionState } from "./useConnection";
import { hubSubject, type HubPerspective } from "./perspective";

export { hubSubject };

/** Current device perspective relative to the connected Hub. */
export function useHubPerspective(): HubPerspective {
  const connection = useConnectionState();
  const hubInfo = useHubInfo();
  const active = activeHostOfConnection(connection);
  const remote = active?.kind === "remote";
  const hubName =
    hubInfo.data?.machine?.hostname?.trim() ||
    active?.rawHost?.trim() ||
    active?.name?.trim() ||
    undefined;
  return { remote, hubName };
}
