import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

const read = (file: string) => readFileSync(new URL(`../${file}`, import.meta.url), "utf8");

test("menu metadata, optional explanations and desktop shortcuts have distinct fields", () => {
  const menu = read("ui/Menu.tsx");
  assert.match(menu, /metadata\?: \{ text: string; direction\?: "ltr" \}/);
  assert.match(menu, /disabledReason\?: string/);
  assert.match(menu, /shortcut\?: string/);
  assert.doesNotMatch(menu, /\bsub(?:Dir)?\?:|item\.sub\b/);
  assert.match(menu, /showShortcut && item\.shortcut/);
  assert.match(menu, /item\.disabledReason && showReason/);
  assert.match(menu, /if \(item\.disabled\) \{\s*if \(item\.disabledReason\) setDetail/);
  assert.match(menu, /const touch = input === "touch";/);
  assert.match(menu, /const useSheet = layout === "narrow" \|\| touch;/);
  assert.match(menu, /showShortcut=\{!useSheet\} touch=\{touch\}/);
  assert.match(menu, /const showShortcut = !touch && layout !== "narrow";/);
  assert.doesNotMatch(menu, /touch=\{input === "touch"\}/);
  assert.match(menu, /touch && !item\.disabled && item\.tip && <InfoTip/);
  assert.match(menu, /variant === "icon-only"/);
  assert.match(read("features/session/ModelPick.tsx"), /variant=\{compact \? "icon-only"/);
  assert.doesNotMatch(read("features/session/SessionMoreMenu.tsx"), /<kbd>/);
});

test("action menus and composer menus do not render explanations as metadata", () => {
  for (const file of [
    "features/session/SessionMoreMenu.tsx",
    "features/session/viewItems.ts",
    "features/session/useComposerMenus.ts",
    "ui/PermissionPicks.tsx",
    "shell/tabs.tsx",
  ]) {
    assert.doesNotMatch(read(file), /\b(?:sub|subDir|metadata):/g, file);
  }
  for (const file of [
    "features/session/ModelPick.tsx",
    "features/session/WorkRoundPicker.tsx",
    "features/home/homeMenus.tsx",
    "features/browser/BrowserBookmarks.tsx",
    "ui/TaskRowPicks.tsx",
    "ui/ModelChoices.tsx",
    "ui/ReasoningPicks.tsx",
  ]) {
    assert.doesNotMatch(read(file), /\bsub(?:Dir)?:|\.sub\b/g, file);
  }
  assert.doesNotMatch(read("features/session/useSlash.tsx"), /menu-sub/);
  assert.doesNotMatch(read("ui/MentionMenu.tsx"), /menu-sub|\bsub\?:/);
  assert.doesNotMatch(read("features/session/useCompact.ts"), /回复完才能压缩/);
  assert.doesNotMatch(read("features/session/ContextUsageButton.tsx"), /ctxWhy|>\{NO_WINDOW_NOTE\}</);
  assert.doesNotMatch(read("features/session/SessionModeration.tsx"), />\{compact\.blocked\}</);
  assert.doesNotMatch(read("views/Work.tsx"), /看改动|openTool\("graph"\)/);
});

test("sheet actions share menu rows and have only section dividers", () => {
  const menu = read("ui/Menu.tsx");
  const css = read("ui/Menu.module.css");
  assert.equal(menu.match(/<MenuRows /g)?.length, 1);
  assert.match(menu, /<MenuRows [^>]+\/>/);
  assert.match(menu, /<div ref=\{ref\} className=\{styles\.sheetList\}[^>]+>\s*\{rows\}/);
  assert.match(menu, /<div ref=\{ref\} className=\{`menu \$\{styles\.pop\}`\}[^>]+>\s*\{rows\}/);
  assert.doesNotMatch(css, /\.item\s*\+\s*\.item|\.ca-row-menu-item\s*\+\s*\.ca-row-menu-item/);
});

test("the conversation and creation menus use the same model row presentation", () => {
  const session = read("features/session/ModelPick.tsx");
  const choices = read("ui/ModelChoices.tsx");
  assert.match(session, /useModelMenuRows\(/);
  assert.match(session, /modelRow\(\{ plugin: agent\.plugin, model: m, account \}/);
  assert.match(choices, /modelRow\(choice,/);
  assert.match(choices, /metadata: \{ text: choice\.model \}/);
  assert.match(choices, /favoriteKey\(choice\.plugin, choice\.model, choice\.account\)/);
  assert.doesNotMatch(session, /modelFavorites|modelDisplay|onToggleStar:/);
});

test("permission pickers render resolved capabilities and access without reading hub or client state", () => {
  const picks = read("ui/PermissionPicks.tsx");
  assert.doesNotMatch(picks, /from ["']\.\.\/(?:state\/|lib\/features|api)|\b(?:useHubInfo|useOperation|navigator|cursorCannotGuard|scope|plugin)\b/);
  const permission = read("lib/permission.ts");
  const capabilities = read("lib/permissionCapabilities.ts");
  assert.doesNotMatch(permission, /\b(?:navigator|permissionCapabilities|permissionEditAccess|cursorCannotGuard)\b/);
  assert.doesNotMatch(capabilities, /\b(?:navigator|window|useHubInfo|useOperation)\b/);
  assert.match(capabilities, /hostOs: DeviceOs \| undefined/);
  assert.match(picks, /capabilities: PermissionCapabilities/);
  assert.match(picks, /access: PermissionEditAccess/);
  assert.match(picks, /disabledReason: cursorOff \? guardReason : undefined/);
  assert.match(picks, /const off = disabled \|\| !access\.allowed/);

  const controller = read("features/home/useHomeController.ts");
  assert.match(controller, /browseTargetOs = hubInfo\.data\?\.machine\?\.os/);
  assert.match(controller, /useHomeMenus\(\{[\s\S]*?hostOs: browseTargetOs,\s*plugins: plugins\.data,\s*team,/);
  assert.match(controller, /useHomeSubmit\(\{[\s\S]*?chatPermission: menus\.chatPermission,[\s\S]*?workPermission: menus\.workPermission,/);
  assert.doesNotMatch(controller, /\bpermissionCapabilities\b/);
  assert.doesNotMatch(controller, /useOperation\("agent\.settings"\)/);
  const menus = read("features/home/useHomeMenus.ts");
  assert.match(menus, /chatPermissionCapabilities = permissionCapabilities\(\{\s*hostOs,/);
  assert.match(menus, /workPermissionCapabilities = permissionCapabilities\(\{\s*hostOs,/);
  assert.match(menus, /cursorNative: plugins\?\.find\(\(plugin\) => plugin\.name === chatModel\?\.plugin\)\?\.driver === "cursor-native"/);
  assert.match(menus, /cursorNative: team\.some\(\(member\) => plugins\?\.some\(\s*\(plugin\) => plugin\.name === member\.plugin && plugin\.driver === "cursor-native"/);
  assert.match(menus, /cursorPlugin: chatModel\?\.plugin === "cursor"/);
  assert.match(menus, /cursorPlugin: team\.some\(\(member\) => member\.plugin === "cursor"\)/);
  assert.match(menus, /capabilities: chatPermissionCapabilities/);
  const home = read("features/home/HomePage.tsx");
  assert.match(home, /<HomeComposer ctrl=\{ctrl\} narrow=\{narrow\} touch=\{touch\} \/>/);
  const composer = read("features/home/HomeComposer.tsx");
  assert.match(composer, /<HomeWorkOptions\b[^>]*permission=\{ctrl\.workPermission\}[^>]*capabilities=\{ctrl\.workPermissionCapabilities\}[^>]*onPermission=\{ctrl\.setWorkPermission\}/);
  assert.match(read("features/home/HomeWorkOptions.tsx"), /<PermissionPicks\b[^>]*value=\{permission\}[^>]*onChange=\{onPermission\}[^>]*capabilities=\{capabilities\} access=\{\{ allowed: true \}\}/);
});

test("conversation more menu has no duplicate pin or shortcut badges", () => {
  const view = read("features/session/viewItems.ts");
  const menu = read("features/session/SessionMoreMenu.tsx");
  const header = read("features/session/SessionHeader.tsx");
  assert.doesNotMatch(view, /togglePinned|usePinned|shortcut:|key: "rail"/);
  assert.doesNotMatch(menu, /shortcut:|<kbd>|置顶/);
  assert.doesNotMatch(header, /PanelRight|key === "rail"/);
  assert.equal((header.match(/className=\{`v3-ib view-toggle/g) ?? []).length, 1);
});

test("short tips share one delegated lifecycle, portal and visual viewport placement", () => {
  const tip = read("ui/Tooltip.tsx");
  assert.match(tip, /role="tooltip"/);
  assert.match(tip, /visualViewport/);
  assert.match(tip, /pointerType === "touch"/);
  assert.match(tip, /focusin/);
  assert.match(tip, /styles\.tip/);
  for (const file of ["ui/InfoTip.tsx", "shell/TitleTip.tsx"]) {
    assert.doesNotMatch(read(file), /createPortal|computePopoverPosition|addEventListener/);
  }
  assert.match(read("app/AppHosts.tsx"), /<TitleTipLayer \/>/);
  assert.doesNotMatch(read("app/AppHosts.tsx"), /desktop && <TitleTipLayer/);
});
