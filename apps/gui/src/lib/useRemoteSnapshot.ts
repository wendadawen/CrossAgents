import { useEffect, useState } from "react";
import type { RemoteClientSnapshot } from "../bridge";
import { getRemoteClient } from "../platform/bridge.ts";

export function useRemoteSnapshot(): RemoteClientSnapshot | undefined {
  const client = getRemoteClient();
  const [snap, setSnap] = useState<RemoteClientSnapshot | undefined>(() => client?.getSnapshot());

  useEffect(() => {
    if (!client) {
      setSnap(undefined);
      return;
    }
    setSnap(client.getSnapshot());
    return client.onSnapshot(setSnap);
  }, [client]);

  return snap;
}
