// The model a conversation, a Leader or a teammate runs on, as menus: models grouped by vendor,
// and by usable login when a vendor has several, so picking a model also picks who pays for it.
// One place for the home composer and the team editor (team.tsx).

import type { PluginInfo } from "@bindings/PluginInfo";
import { VendorMark } from "./components";
import { preferredAccount } from "./lib/accounts";
import { modelDisplay } from "./lib/modelDisplay";
import { favoriteKey, toggleFavorite, useModelFavorites } from "./lib/modelFavorites";
import { emptyReasonMessage, projectSelectableModels } from "./lib/modelPicker";
import { prettyModel, shortModelLabel, vendorLabel } from "./lib/models";
import { formatAccountLabel } from "./lib/perspective";
import { useQuota } from "./lib/quotaStore";
import { cursorMode, reasoningModels, usesVariantReasoning } from "./lib/reasoning";
import type { Choice } from "./lib/team";
import { useHubPerspective } from "./lib/usePerspective";
import type { MenuItem } from "./menu";

export const sameChoice = (a: Choice | undefined, b: Choice) =>
  !!a && a.plugin === b.plugin && a.model === b.model && (a.account ?? "") === (b.account ?? "");

/** `short`: a phone has room for the model's name only on a chip. */
export function useModelChoices(
  plugins: PluginInfo[] | undefined,
  short = false,
  opts?: { isRemoteNode?: boolean },
) {
  const quota = useQuota();
  const favorites = useModelFavorites();
  const perspective = useHubPerspective();
  const accounts = quota.data?.accounts ?? [];
  const quotaLoaded = quota.data !== undefined;
  const isRemoteNode =
    opts?.isRemoteNode ?? (plugins ?? []).some((p) => p.cli?.described_by === "remote-node");

  const projection = projectSelectableModels(plugins ?? [], accounts, {
    quotaLoaded,
    isRemoteNode,
  });
  const offered = projection.usablePlugins;
  const usableAccountsOf = projection.usableAccountsOf;
  const modelsFor = (p: PluginInfo, account?: string) => projection.modelsFor(p.name, account);

  const accountLabel = (id?: string) => {
    const a = accounts.find((x) => x.account.id === id);
    return a ? formatAccountLabel(a.account.label, a.account.id, perspective) : undefined;
  };
  const nameOf = (c: Choice) =>
    usesVariantReasoning(c.plugin)
      ? prettyModel(cursorMode(c.model).base)
      : modelDisplay(c.plugin, c.model, accounts, c.account).label;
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
              title: `${vendorLabel(p.name)} · ${formatAccountLabel(a.account.label, a.account.id, perspective)}`,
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
            const display = modelDisplay(p.name, m, accounts, account);
            const fkey = favoriteKey(p.name, m, account);
            const starred = favorites.has(fkey);
            const item: MenuItem = {
              kind: "item",
              key: `${p.name}/${account ?? ""}/${m}`,
              label: nameOf(choice),
              sub: m,
              searchText: [vendorLabel(p.name), display.description].filter(Boolean).join(" "),
              icon: <VendorMark plugin={p.name} size={14} />,
              on: isOn(choice),
              starred,
              onToggleStar: () => toggleFavorite(fkey),
              onPick: () => onPick(choice),
            };
            if (starred) favItems.push({ ...item, key: `fav/${item.key}` });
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
