// Account facts the settings, usage and model menus all read the same way: a relay's host, the
// login a vendor's agents run on when none is picked, and the models a relay offers.

import type { AccountQuota } from "@bindings/AccountQuota";

/** Vendors that take a relay / API account (the hub refuses one for the others). */
export const RELAY_VENDORS: readonly string[] = ["claude", "codex"];

const LOOPBACK = /^(localhost|127(?:\.\d{1,3}){3}|0\.0\.0\.0|\[?::1\]?)$/i;

/**
 * A relay's address as a short hint: its host ("relay.example.test"), or 本机中转 for a
 * loopback one. Never the path, the port's credentials or a key.
 */
export function relayHint(baseUrl: string | null | undefined): string | undefined {
  const raw = baseUrl?.trim();
  if (!raw) return undefined;
  let host: string;
  try {
    host = new URL(/^[a-z][a-z0-9+.-]*:\/\//i.test(raw) ? raw : `http://${raw}`).hostname;
  } catch {
    return undefined;
  }
  if (!host) return undefined;
  return LOOPBACK.test(host) ? "本机中转" : host.replace(/^\[|\]$/g, "");
}

/** 可用模型 as typed: one per line (commas also split), blanks and repeats dropped. */
export function parseModelList(text: string): string[] {
  const seen = new Set<string>();
  for (const part of text.split(/[\n,，]/)) {
    const m = part.trim();
    if (m) seen.add(m);
  }
  return [...seen];
}

/** Whether an account is logged in and neither paused for risk nor blocked on egress. */
export function isAccountUsable(a: AccountQuota): boolean {
  return Boolean(a.status.logged_in && !a.at_risk && !a.egress_block);
}

/**
 * The account a vendor's agent runs on when none is picked: strictly the first usable
 * logged-in account (never an unlogged-in, at-risk, or egress-blocked one).
 */
export function preferredAccount(accounts: readonly AccountQuota[]): AccountQuota | undefined {
  return accounts.find(isAccountUsable);
}
