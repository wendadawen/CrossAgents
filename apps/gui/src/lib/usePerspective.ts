import { useHubInfo } from "../hub";
import { useConnectionState } from "./useConnection";
import type { HubPerspective } from "./perspective";

/** Current device perspective relative to the connected Hub. */
export function useHubPerspective(): HubPerspective {
  const connection = useConnectionState();
  const hubInfo = useHubInfo();
  const remote = connection?.mode === "remote";
  const hubName =
    hubInfo.data?.machine?.hostname?.trim() ||
    connection?.remote?.target.host?.trim() ||
    undefined;
  return { remote, hubName };
}
