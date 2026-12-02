import { useState } from "react";
import { api, errorText } from "../api";
import { seedNetworkOverview, useSharedNetwork } from "../state/hub";

export function useNetworkData() {
  const network = useSharedNetwork();
  const overview = network.data;
  const [probingAll, setProbingAll] = useState(false);
  const [probingId, setProbingId] = useState<string>();
  const [saving, setSaving] = useState(false);
  const [actionError, setActionError] = useState<string>();
  const [adding, setAdding] = useState(false);
  const [customUrl, setCustomUrl] = useState("");
  const [customLabel, setCustomLabel] = useState("");
  const error = actionError ?? network.error;

  async function saveDefaultProxy(next: string | null) {
    setSaving(true);
    setActionError(undefined);
    try {
      const updated = await api.updateNetwork({ default_proxy: next });
      seedNetworkOverview(updated);
      const probed = await api.probeNetwork({});
      seedNetworkOverview(probed);
    } catch (err) {
      setActionError(errorText(err));
    } finally {
      setSaving(false);
    }
  }

  async function toggleCnGuard(provider: string) {
    if (!overview) return;
    setSaving(true);
    setActionError(undefined);
    const active = new Set(overview.cn_guard_providers);
    if (active.has(provider)) {
      active.delete(provider);
    } else {
      active.add(provider);
    }
    try {
      seedNetworkOverview(await api.updateNetwork({ cn_guard_providers: [...active] }));
    } catch (err) {
      setActionError(errorText(err));
    } finally {
      setSaving(false);
    }
  }

  async function saveAccountProxy(accountId: string, next: string | null) {
    setProbingId(accountId);
    setActionError(undefined);
    try {
      await api.setAccountEgress(accountId, { proxy: next });
      seedNetworkOverview(await api.probeNetwork({ account_id: accountId }));
    } catch (err) {
      setActionError(errorText(err));
    } finally {
      setProbingId((cur) => (cur === accountId ? undefined : cur));
    }
  }

  async function probeAll() {
    setProbingAll(true);
    setActionError(undefined);
    try {
      seedNetworkOverview(await api.probeNetwork({}));
    } catch (err) {
      setActionError(errorText(err));
    } finally {
      setProbingAll(false);
    }
  }

  async function probeOne(accountId: string) {
    setProbingId(accountId);
    setActionError(undefined);
    try {
      seedNetworkOverview(await api.probeNetwork({ account_id: accountId }));
    } catch (err) {
      setActionError(errorText(err));
    } finally {
      setProbingId((cur) => (cur === accountId ? undefined : cur));
    }
  }

  async function addCustomProxy(setAsDefault: boolean) {
    const url = customUrl.trim();
    if (!url) return;
    setSaving(true);
    setActionError(undefined);
    try {
      await api.saveEgressProxy({
        url,
        label: customLabel.trim() || undefined,
      });
      if (setAsDefault) {
        const normalized = url.includes("://") ? url : `http://${url}`;
        const next = await api.updateNetwork({ default_proxy: normalized });
        seedNetworkOverview(next);
        seedNetworkOverview(await api.probeNetwork({}));
      } else {
        seedNetworkOverview(await api.network());
      }
      setCustomUrl("");
      setCustomLabel("");
      setAdding(false);
    } catch (err) {
      setActionError(errorText(err));
    } finally {
      setSaving(false);
    }
  }

  async function removeCustomProxy(url: string) {
    setSaving(true);
    setActionError(undefined);
    try {
      await api.saveEgressProxy({ url, remove: true });
      if (overview?.default_proxy?.toLowerCase() === url.toLowerCase()) {
        seedNetworkOverview(await api.updateNetwork({ default_proxy: null }));
      } else {
        seedNetworkOverview(await api.network());
      }
    } catch (err) {
      setActionError(errorText(err));
    } finally {
      setSaving(false);
    }
  }

  return {
    network,
    overview,
    probingAll,
    probingId,
    saving,
    error,
    adding,
    setAdding,
    customUrl,
    setCustomUrl,
    customLabel,
    setCustomLabel,
    saveDefaultProxy,
    toggleCnGuard,
    saveAccountProxy,
    probeAll,
    probeOne,
    addCustomProxy,
    removeCustomProxy,
  };
}
