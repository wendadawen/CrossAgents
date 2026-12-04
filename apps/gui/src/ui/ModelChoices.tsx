// Shared model menu rows for conversations, Leaders and teammates. New model choices are grouped
// by usable vendor and login, so picking a model also picks who pays for it.

import type { PluginInfo } from "@bindings/PluginInfo";
import type { AccountQuota } from "@bindings/AccountQuota";
import { VendorMark } from ".";
import type { MenuItem } from "./Menu";
import { preferredAccount } from "../lib/accounts";
import { modelDisplay } from "../lib/modelDisplay";
import { favoriteKey, toggleFavorite, useModelFavorites } from "../lib/modelFavorites";
import { emptyReasonMessage, projectSelectableModels } from "../lib/modelPicker";
import { prettyModel, shortModelLabel, vendorLabel } from "../lib/models";
import { useQuota } from "../lib/quotaStore";
import { cursorMode, reasoningModels, usesVariantReasoning } from "../lib/reasoning";
import type { Choice } from "../lib/team";

export const sameChoice = (a: Choice | undefined, b: Choice) =>
  !!a && a.plugin === b.plugin && a.model === b.model && (a.account ?? "") === (b.account ?? "");

/** Shared model row presentation. Callers decide which models their menu may offer. */
export function useModelMenuRows(accounts: readonly AccountQuota[]) {
  const favorites = useModelFavorites();
  const describe = (choice: Choice) => {
    const display = modelDisplay(choice.plugin, choice.model, accounts, choice.account);
    const label = usesVariantReasoning(choice.plugin) ? prettyModel(cursorMode(choice.model).base) : display.label;
    return { ...display, label };
  };
  const nameOf = (choice: Choice) => describe(choice).label;
  const modelRow = (choice: Choice, key: string, on: boolean, onPick: () => void) => {
    const { label, description } = describe(choice);
    const fkey = favoriteKey(choice.plugin, choice.model, choice.account);
    return {
      kind: "item",
      key,
      label,
      metadata: { text: choice.model },
      searchText: description ?? undefined,
      icon: <VendorMark plugin={choice.plugin} size={14} />,
      on,
      starred: favorites.has(fkey),
      onToggleStar: () => toggleFavorite(fkey),
      onPick,
    } satisfies MenuItem;
  };
  return { nameOf, modelRow };
}

/** `short`: a phone has room for the model's name only on a chip. */
export function useModelChoices(
  plugins: PluginInfo[] | undefined,
  short = false,
) {
  const quota = useQuota();
  const accounts = quota.data?.accounts ?? [];
  const quotaLoaded = quota.data !== undefined;
  const { nameOf, modelRow } = useModelMenuRows(accounts);

  const projection = projectSelectableModels(plugins ?? [], accounts, {
    quotaLoaded,
  });
  const offered = projection.usablePlugins;
  const usableAccountsOf = projection.usableAccountsOf;
  const modelsFor = (p: PluginInfo, account?: string) => projection.modelsFor(p.name, account);

  const accountLabel = (id?: string) => {
    const a = accounts.find((x) => x.account.id === id);
    return a ? (a.account.label?.trim() || a.account.id) : undefined;
  };
  // No login picked: the usable one the hub will run it on.
  const loginOf = (c: Choice) => {
    const logins = usableAccountsOf(c.plugin);
    if (logins.length <= 1) return undefined;
    const validAccount = c.account && logins.some((a) => a.account.id === c.account) ? c.account : undefined;
    return accountLabel(validAccount) ?? accountLabel(preferredAccount(logins)?.account.id);
  };

  /** Models by runnable vendor; a vendor with several usable logins gets a group per usable login. */
  const modelMenu = (isOn: (c: Choice) => boolean, onPick: (c: Choice) => void): MenuItem[] => {
    const favItems: MenuItem[] = [];
    const grouped = offered.flatMap((p): MenuItem[] => {
      const logins = usableAccountsOf(p.name);
      const groups =
        logins.length > 1
          ? logins.map((a) => ({
              account: a.account.id,
              title: `${vendorLabel(p.name)} · ${a.account.label?.trim() || a.account.id}`,
            }))
          : [{ account: undefined, title: vendorLabel(p.name) }];
      return groups.flatMap(({ account, title }): MenuItem[] => {
        const list = modelsFor(p, account);
        if (list.length === 0) return [];
        const currentForGroup = list.find((m) => isOn({ plugin: p.name, model: m, ...(account ? { account } : {}) }));
        return [
          { kind: "header", key: `h-${p.name}-${account ?? ""}`, label: title },
          ...reasoningModels(p.name, list, currentForGroup).map((m): MenuItem => {
            const choice: Choice = { plugin: p.name, model: m, ...(account ? { account } : {}) };
            const row = modelRow(choice, `${p.name}/${account ?? ""}/${m}`, isOn(choice), () => onPick(choice));
            const item = {
              ...row,
              searchText: [vendorLabel(p.name), row.searchText].filter(Boolean).join(" "),
            };
            if (item.starred) favItems.push({ ...item, key: `fav/${item.key}` });
            return item;
          }),
        ];
      });
    });
    return favItems.length > 0 ? [{ kind: "header", key: "h-fav", label: "常用模型" }, ...favItems, ...grouped] : grouped;
  };

  /** "Claude Opus 5.5", plus the login when the vendor has more than one usable login. */
  const choiceLabel = (c: Choice) => {
    const login = loginOf(c);
    return `${vendorLabel(c.plugin)} ${nameOf(c)}${login ? ` · ${login}` : ""}`;
  };
  /**
   * What a chip writes: only the model's own name, without the vendor and without a gateway's
   * word (`DeepSeek V4.1 Flash`, not `With Tokenhub Deepseek V4.1 Flash`). The mark already names
   * the vendor, and a long account name here is what pushed the other chips onto a second line.
   * The whole name stays in the chip's tooltip. With `short` the login is in the menu only.
   */
  const chipLabel = (c: Choice) => {
    const login = loginOf(c);
    return `${shortModelLabel(nameOf(c))}${login && !short ? `（${login}）` : ""}`;
  };

  return {
    offered,
    modelMenu,
    choiceLabel,
    chipLabel,
    usableAccountsOf,
    modelsFor: projection.modelsFor,
    isValidChoice: projection.isValidChoice,
    defaultChoice: projection.defaultChoice,
    emptyReason: projection.emptyReason,
    emptyMessage: emptyReasonMessage(projection.emptyReason),
  };
}
