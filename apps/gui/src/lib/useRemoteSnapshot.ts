import { useEffect, useState } from "react";
import type { RemoteClientSnapshot } from "../bridge";

export function useRemoteSnapshot(): RemoteClientSnapshot | undefined {
  const client = window.crossagents?.remoteClient;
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
