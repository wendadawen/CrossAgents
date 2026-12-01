// The model a conversation, a Leader or a teammate runs on, as menus: models grouped by vendor,
// and by login when a vendor has several, so picking a model also picks who pays for it. One
// place for the home composer and the team editor (team.tsx).

import type { PluginInfo } from "@bindings/PluginInfo";
import { VendorMark } from "./components";
import { modelDisplay } from "./lib/modelDisplay";
import { favoriteKey, toggleFavorite, useModelFavorites } from "./lib/modelFavorites";
import { prettyModel, shortModelLabel, vendorLabel } from "./lib/models";
import { formatAccountLabel } from "./lib/perspective";
import { cursorMode, reasoningModels, usesVariantReasoning } from "./lib/reasoning";
import type { Choice } from "./lib/team";
import { useQuota } from "./lib/quotaStore";
import { preferredAccount } from "./lib/accounts";
import { useHubPerspective } from "./lib/usePerspective";
import type { MenuItem } from "./menu";

export const sameChoice = (a: Choice | undefined, b: Choice) => !!a && a.plugin === b.plugin && a.model === b.model && (a.account ?? "") === (b.account ?? "");

/** `short`: a phone has room for the model's name only on a chip. */
export function useModelChoices(plugins: PluginInfo[] | undefined, short = false) {
  const quota = useQuota();
  const favorites = useModelFavorites();
  const perspective = useHubPerspective();
  const accounts = quota.data?.accounts ?? [];
  const offered = (plugins ?? []).filter((p) => p.models.length > 0);
  // Logins per vendor: with more than one, the model menus also say which login pays.
  const accountsOf = (plugin: string) => accounts.filter((a) => a.account.provider === plugin);
  /**
   * One login's models (what it reported), else the vendor's; a list set in config.toml
   * wins. Narrowed to the models picked in settings, unless that leaves this login none.
   */
  const modelsFor = (p: PluginInfo, account?: string): string[] => {
    if (p.models_pinned || !account) return p.models;
    const own = accounts.find((a) => a.account.id === account)?.models.map((m) => m.id) ?? [];
    const sel = p.selection;
    const picked = sel.mode === "all" ? own : sel.mode === "none" ? [] : own.filter((m) => sel.models.includes(m));
    return sel.mode === "none" ? [] : (picked.length ? picked : p.models);
  };
  const accountLabel = (id?: string) => {
    const a = accounts.find((x) => x.account.id === id);
    return a ? formatAccountLabel(a.account.label, a.account.id, perspective) : undefined;
  };
  const nameOf = (c: Choice) => (usesVariantReasoning(c.plugin) ? prettyModel(cursorMode(c.model).base) : modelDisplay(c.plugin, c.model, accounts, c.account).label);
  // No login picked: the one the hub will run it on.
  const loginOf = (c: Choice) => {
    const logins = accountsOf(c.plugin);
    if (logins.length <= 1) return undefined;
    return accountLabel(c.account) ?? accountLabel(preferredAccount(logins)?.account.id);
  };

  /** Models by vendor; a vendor with several logins gets a group per login. */
  const modelMenu = (isOn: (c: Choice) => boolean, onPick: (c: Choice) => void): MenuItem[] => {
    const favItems: MenuItem[] = [];
    const grouped = offered.flatMap((p): MenuItem[] => {
      const logins = accountsOf(p.name);
      const groups =
        logins.length > 1
          ? logins.map((a) => ({ account: a.account.id, title: `${vendorLabel(p.name)} · ${formatAccountLabel(a.account.label, a.account.id, perspective)}` }))
          : [{ account: undefined, title: vendorLabel(p.name) }];
      return groups.flatMap(({ account, title }): MenuItem[] => [
        { kind: "header", key: `h-${p.name}-${account ?? ""}`, label: title },
        ...reasoningModels(p.name, modelsFor(p, account), modelsFor(p, account).find((m) => isOn({ plugin: p.name, model: m, ...(account ? { account } : {}) }))).map((m): MenuItem => {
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
      ]);
    });
    return favItems.length > 0 ? [{ kind: "header", key: "h-fav", label: "常用模型" }, ...favItems, ...grouped] : grouped;
  };

  /** "Claude Opus 5.5", plus the login when the vendor has more than one. */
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

  return { offered, modelMenu, choiceLabel, chipLabel };
}
