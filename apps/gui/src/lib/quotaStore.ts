import { useEffect } from "react";
import type { Event as HubEvent } from "@bindings/Event";
import { api } from "../api";
import {
  HUB_KEYS,
  prefetchHubResource,
  refreshHubResource,
  useSharedHubResource,
} from "../state/hubCacheStore";

/** Live figures are cached by the hub for a minute; re-read about as often. */
const REFRESH_MS = 60_000;

function quotaVisible() {
  return typeof document === "undefined" || document.visibilityState === "visible";
}

const loadQuota = () => api.quota();
const isQuotaEvent = (e: HubEvent) => e.type.startsWith("account.") || e.type === "network.changed";
let quotaSubscribers = 0;
let quotaTimer: ReturnType<typeof setInterval> | undefined;

function ensureQuotaIfVisible() {
  if (!quotaVisible()) return;
  prefetchHubResource(HUB_KEYS.quota, loadQuota, isQuotaEvent, {
    maxAgeMs: REFRESH_MS,
    canLoad: quotaVisible,
    pinned: true,
  });
}

function periodicQuotaRefresh() {
  if (quotaVisible()) void refreshHubResource(HUB_KEYS.quota);
}

export function prefetchQuota() {
  ensureQuotaIfVisible();
}

export function useQuota() {
  // Even the sidebar's quota summary can start vendor CLIs through the hub.
  const quota = useSharedHubResource(HUB_KEYS.quota, loadQuota, isQuotaEvent, {
    maxAgeMs: REFRESH_MS,
    canLoad: quotaVisible,
    pinned: true,
  });
  useEffect(() => {
    quotaSubscribers++;
    if (quotaSubscribers === 1 && typeof window !== "undefined" && typeof document !== "undefined") {
      quotaTimer = setInterval(periodicQuotaRefresh, REFRESH_MS);
      window.addEventListener("focus", ensureQuotaIfVisible);
      document.addEventListener("visibilitychange", ensureQuotaIfVisible);
    }
    return () => {
      quotaSubscribers = Math.max(0, quotaSubscribers - 1);
      if (quotaSubscribers === 0 && typeof window !== "undefined" && typeof document !== "undefined") {
        clearInterval(quotaTimer);
        quotaTimer = undefined;
        window.removeEventListener("focus", ensureQuotaIfVisible);
        document.removeEventListener("visibilitychange", ensureQuotaIfVisible);
      }
    };
  }, []);
  return quota;
}
