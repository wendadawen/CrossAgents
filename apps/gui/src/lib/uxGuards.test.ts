import assert from "node:assert/strict";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const srcDir = fileURLToPath(new URL("..", import.meta.url));
const repoRoot = join(srcDir, "../../..");

function readGui(rel: string): string {
  return readFileSync(join(srcDir, rel), "utf8");
}

function walkFiles(dir: string): string[] {
  const out: string[] = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = join(dir, entry.name);
    if (entry.isDirectory()) out.push(...walkFiles(full));
    else out.push(full);
  }
  return out;
}

test("workspace display never derives a name from the execution directory", () => {
  const pane = readGui("features/files/FilesPanePage.tsx");
  const tree = readGui("features/files/TreeView.tsx");
  const viewer = readGui("features/files/FileViewerPage.tsx");
  const workspace = readGui("features/files/useScopeWorkspace.ts");
  const notes = readGui("features/session/ConversationNotes.tsx");
  const terminal = readGui("shell/terminal.tsx");
  const workspaceData = readGui("state/workspace.ts");

  assert.match(pane, /useScopeWorkspaceName\(scope\)/);
  assert.match(pane, /workspaceName=\{workspaceName \?\?/);
  assert.match(pane, /root=\{b\.root\}/);
  assert.match(tree, /\{workspaceName\}/);
  assert.doesNotMatch(tree, /rootLabel|\{root\}/);
  assert.match(viewer, /useScopeWorkspaceName\(scope\)/);
  assert.match(viewer, /\{workspaceName && <> · \{workspaceName\}/);
  assert.doesNotMatch(viewer, /\{root &&|· \{root\}/);
  assert.match(workspace, /scopeWorkspacePath\(scope, agent, detail\.data\?\.run\)/);
  assert.doesNotMatch(notes, /agent\.cwd/);
  assert.match(notes, /wsName\(projectPath\)/);
  assert.match(terminal, /await getRunWorkspaceRoot\(target\.run\)/);
  assert.doesNotMatch(terminal, /api\.filesTree\(/);
  assert.match(workspaceData, /return \(await api\.filesTree\(\{ kind: "run", run \}\)\)\.root/);
  assert.match(terminal, /createTerminal\(\{ cwd, project: target\.project,/);
  assert.doesNotMatch(terminal, /cwd\s*=\s*repo/);
});

test("Usage view uses unified InfoTip instead of local Info popover", () => {
  const usageTsx = readGui("views/Quota.tsx");
  const servicesCss = readGui("views/services/Services.module.css");
  assert.equal(/\bfunction\s+Info\s*\(/.test(usageTsx), false);
  assert.equal(existsSync(join(srcDir, "usage.css")), false);
  assert.equal(/\.usage-info\b/.test(servicesCss), false);
});

test("Quota keeps card view only and removes legacy list switcher", () => {
  const quotaTsx = readGui("views/Quota.tsx");
  const pagesCss = readGui("styles/pages.css");
  assert.equal(/accounts-list/.test(quotaTsx), false);
  assert.equal(/aria-label="账号视图"/.test(quotaTsx), false);
  assert.equal(/\.accounts-list\b/.test(pagesCss), false);
});

test("Home composer removes verbose remote path placeholder chip copy", () => {
  const homeTsx = readGui("features/home/HomePage.tsx") + readGui("features/home/HomeComposer.tsx");
  assert.equal(homeTsx.includes("输入中心上的路径"), false);
});

test("VendorCliSection omits legacy intro and local-only CLI heading", () => {
  const cliSectionTsx = readGui("views/services/VendorCliSection.tsx");
  assert.equal(cliSectionTsx.includes("开场说明"), false);
  assert.equal(cliSectionTsx.includes("<h2>本机的 CLI</h2>"), false);
});

test("every CSS custom property referenced without a fallback is defined", () => {
  const files = walkFiles(srcDir);
  const defs = new Set<string>(["--sidebar-width"]);
  const cssFiles: string[] = [];

  for (const f of files) {
    if (!/\.(css|tsx?)$/.test(f)) continue;
    const text = readFileSync(f, "utf8");
    for (const m of text.matchAll(/(?:--[a-zA-Z0-9_-]+)\s*:/g)) {
      defs.add(m[0].replace(/\s*:$/, ""));
    }
    for (const m of text.matchAll(/["'](--[a-zA-Z0-9_-]+)["']/g)) {
      defs.add(m[1]);
    }
    if (f.endsWith(".css")) cssFiles.push(f);
  }

  const missing: string[] = [];
  for (const f of cssFiles) {
    const css = readFileSync(f, "utf8");
    for (const m of css.matchAll(/var\(\s*(--[a-zA-Z0-9_-]+)\s*\)/g)) {
      if (!defs.has(m[1])) missing.push(`${f}: ${m[1]}`);
    }
  }
  assert.deepEqual(missing, []);
});

test("navigation replaces transient #/new route and uses semantic stepBack", () => {
  const homeTsx = readGui("features/home/HomePage.tsx");
  const backButtonTsx = readGui("shell/BackButton.tsx");
  assert.equal(homeTsx.includes('replaceNavigate("s"'), true);
  assert.equal(homeTsx.includes('replaceNavigate("work"'), true);
  assert.equal(homeTsx.includes("pickFolder"), false);
  assert.equal(backButtonTsx.includes("stepBack(route)"), true);
});

test("remoteBridge syncs device.updated metadata and handles POST outcome_unknown", () => {
  const remoteBridgeTs = readGui("remote/remoteBridge.ts");
  assert.equal(remoteBridgeTs.includes('"device.updated"'), true);
  assert.equal(remoteBridgeTs.includes("syncDeviceMeta"), true);
  assert.equal(remoteBridgeTs.includes('"outcome_unknown"'), true);
});

test("mobile focus guards suppress unwanted keyboard popups on touchscreens", () => {
  const menuTsx = readGui("ui/Menu.tsx");
  const composerTsx = readGui("features/session/SessionComposer.tsx");
  const homeTsx = readGui("features/home/HomeComposer.tsx");
  assert.equal(menuTsx.includes("!touch"), true);
  assert.equal(composerTsx.includes("if (!touch && !plan)"), true);
  assert.equal(homeTsx.includes("autoFocus={!touch}"), true);
  assert.match(readGui("ui/Composer.tsx"), /autoFocus=\{autoFocus\}/);
});

test("unified reasoning selector and non-wrapping composer/device layouts are intact", () => {
  const homeTsx = readGui("features/home/HomeComposer.tsx");
  const pagesCss = readGui("styles/pages.css");
  const settingsCss = readGui("views/Settings.module.css");
  const sessionCss = readGui("styles/session.css");
  const mainTsx = readGui("main.tsx");
  const composerCss = readGui("ui/Composer.module.css");
  assert.equal(existsSync(join(srcDir, "phone.css")), false);
  assert.equal(existsSync(join(srcDir, "mobile.css")), false);
  assert.equal(existsSync(join(srcDir, "styles.css")), false);
  assert.equal(existsSync(join(srcDir, "shell/shell.css")), false);
  assert.equal(mainTsx.includes("phone.css"), false);
  assert.equal(mainTsx.includes("mobile.css"), false);
  assert.equal(mainTsx.includes("styles.css"), false);
  assert.equal(mainTsx.includes("shell.css"), false);
  assert.equal(mainTsx.includes("./styles/session.css"), true);
  // Model and reasoning are one chip: the reasoning sits in the model menu's footer.
  assert.equal(homeTsx.includes("footer={ctrl.effortFooter}"), true);
  assert.equal(/usesVariantReasoning\(activePlugin\?\.name\)\s*&&\s*\(\s*<ReasoningPicks/.test(homeTsx), false);
  assert.equal(/\.device-level-select\)\s*\{[^}]*width:\s*auto;/.test(settingsCss), true);
  assert.match(composerCss, /\.card\s*\{[^}]*display:\s*grid;/);
  assert.equal(pagesCss.includes("@container app (max-width: 719px)"), true);
  assert.equal(/\.pane\s*>\s*\.topbar\s*\{[^}]*flex-wrap:\s*nowrap;/.test(pagesCss), true);
  assert.match(composerCss, /\.card\s*\{[^}]*grid-template-columns:\s*max-content minmax\(0, 1fr\) max-content;/);
  assert.match(composerCss, /container-type:\s*inline-size/);
  assert.doesNotMatch(composerCss, /@container app|\.bar\b/);
  assert.doesNotMatch(sessionCss, /\.composer\b|\.home-composer\b/);
  assert.equal(sessionCss.includes(".phase-models"), false);
});

test("network UI uses zero proxy jargon and lives inside unified ServicesSettingsPage", () => {
  const banned = ["HTTP代理", "HTTP 代理", "TUN", "出站网络策略", "仅系统代理", "允许直连（无代理）"];
  for (const rel of ["views/Network.tsx", "views/Settings.tsx", "views/settings/ServicesSettingsPage.tsx", "views/Services.tsx", "views/Quota.tsx", "views/services/VendorCliSection.tsx"]) {
    const src = readGui(rel);
    for (const term of banned) {
      assert.equal(src.includes(term), false, `${rel} must not contain banned proxy jargon: ${term}`);
    }
  }
  const servicesSettingsTsx = readGui("views/settings/ServicesSettingsPage.tsx");
  const cliSectionTsx = readGui("views/services/VendorCliSection.tsx");
  assert.equal(servicesSettingsTsx.includes('key: "proxy"'), true);
  assert.equal(servicesSettingsTsx.includes('label: "代理"'), true);
  assert.equal(cliSectionTsx.includes("EgressPicker"), false);
});

test("screenshot UI fixes: ctx-pop-topbar, no auto-name badge, icon-only copy/quote", () => {
  const ctxTsx = readGui("features/session/ContextUsageButton.tsx");
  const sessionTsx = readGui("features/session/SessionPage.tsx");
  const msgTsx = readGui("features/session/SessionMessage.tsx");

  assert.equal(ctxTsx.includes("ctx-pop-topbar"), true);
  assert.equal(/variant === "rail" \? "ctx-pop-rail" : "topbar"/.test(ctxTsx), false);
  assert.equal(sessionTsx.includes("自动命名"), false);
  assert.equal(msgTsx.includes("<CopyButton className=\"msg-copy\" text={turn.input} iconOnly"), true);
  assert.equal(msgTsx.includes("<Quote"), true);
  assert.equal(msgTsx.includes(">引用</button>"), false);
});

test("link diagnostic note wraps cleanly on mobile and WebRTC dual data plane is removed", () => {
  const connectionTsx = readGui("features/connection/TunnelStatus.tsx");
  const networkCss = readGui("views/Network.module.css");

  assert.equal(existsSync(join(srcDir, "remote/webrtc.ts")), false);
  assert.equal(existsSync(join(srcDir, "remote/transport/hybridTransport.ts")), false);
  assert.equal(connectionTsx.includes("p2p-diag-note"), true);
  assert.equal(/<span className=\{`chip[^`]*`\}>\{p2pNote\}/.test(connectionTsx), false);
  assert.equal(/\.p2p-diag-note\)\s*\{[^}]*overflow-wrap:\s*anywhere;/.test(networkCss), true);
});

test("Settings consolidates to 4 crisp pages with zero legacy aliases, no DeviceRow rename, and single 720px breakpoint", () => {
  const settingsTsx = readGui("views/Settings.tsx");
  const servicesTsx = readGui("views/Services.tsx");
  const quotaTsx = readGui("views/Quota.tsx");
  const cliSectionTsx = readGui("views/services/VendorCliSection.tsx");
  const devicesTsx = readGui("views/Devices.tsx");
  const apiTs = readGui("api.ts");
  const networkTsx = readGui("views/Network.tsx");
  const usageTsx = quotaTsx;

  assert.equal(settingsTsx.includes('key: "hosts"'), true);
  assert.equal(settingsTsx.includes('key: "device"'), true);
  assert.equal(settingsTsx.includes('key: "services"'), true);
  assert.equal(settingsTsx.includes('key: "preferences"'), true);
  for (const removed of ["models", "agents", "nodes", "connection", "devices", "appearance", "usage", "network", "about", "git", "notes"]) {
    assert.equal(settingsTsx.includes(`key: "${removed}"`), false, `Settings must not keep legacy key "${removed}"`);
    assert.equal(settingsTsx.includes(`=== "${removed}"`), false, `Settings must not keep legacy alias "${removed}"`);
    assert.equal(settingsTsx.includes(`case "${removed}"`), false, `Settings must not keep legacy case "${removed}"`);
  }

  assert.equal(existsSync(join(srcDir, "views/Connection.tsx")), false);
  assert.equal(existsSync(join(srcDir, "views/Git.tsx")), false);
  assert.equal(existsSync(join(srcDir, "views/ProfileEditor.tsx")), false);
  assert.equal(existsSync(join(srcDir, "features/settings/NotesPage.tsx")), false);
  assert.equal(existsSync(join(srcDir, "features/settings/HubPage.tsx")), false);
  assert.equal(existsSync(join(srcDir, "strips.tsx")), false);

  assert.equal(devicesTsx.includes("renameDeviceById"), false);
  assert.equal((devicesTsx + readGui("views/useDevicesData.ts")).includes("setHubName"), true);
  assert.equal(apiTs.includes("renameSelfDevice"), true);
  assert.equal(apiTs.includes("updateProfile"), false);

  assert.equal(servicesTsx.includes("service-tabs"), true);
  assert.equal(servicesTsx.includes("<VendorCliSection"), true);
  assert.equal(servicesTsx.includes("<VendorAccountsSection"), true);
  assert.equal(servicesTsx.includes("<VendorModelsSection"), true);

  assert.equal(quotaTsx.includes("EgressPicker"), false);
  assert.equal(quotaTsx.includes("probeNetwork"), false);
  assert.equal(quotaTsx.includes("测 IP"), false);
  const quotaSectionSrc = quotaTsx.slice(quotaTsx.indexOf("export function QuotaSection"));
  assert.equal(quotaSectionSrc.includes("添加账号"), false);
  assert.equal(quotaSectionSrc.includes("管理账号"), false);
  assert.equal(usageTsx.includes("管理账号"), false);

  // 外部接入（MCP） is not a settings section any more (the hub's endpoint stays).
  assert.equal(cliSectionTsx.includes("ExternalMcpSection"), false);
  assert.equal(cliSectionTsx.includes("外部接入"), false);
  assert.equal(cliSectionTsx.includes("托管会话"), false);
  assert.equal(networkTsx.includes("全部测 IP"), true);
  assert.equal(networkTsx.includes("测 IP"), true);

  // Unified breakpoint: zero conflicting 759px rules remain anywhere in GUI CSS.
  for (const f of walkFiles(srcDir)) {
    if (!f.endsWith(".css")) continue;
    assert.equal(readFileSync(f, "utf8").includes("759px"), false, `${f} must not use conflicting 759px breakpoint`);
  }
});

test("AI Services isolates tabs by key, keeps TokenUsage out of ServiceAccountCard, supports editing & self-check, and fixes Network add-proxy UX", () => {
  const servicesTsx = readGui("views/Services.tsx");
  const vendorModelsTsx = readGui("views/services/VendorModelsSection.tsx");
  const serviceCardSrc = readGui("views/services/ServiceAccountCard.tsx");
  const networkTsx = readGui("views/Network.tsx");

  assert.equal(servicesTsx.includes("key={`cli-${activeVendor}`}"), true);
  assert.equal(servicesTsx.includes("key={`accounts-${activeVendor}`}"), true);
  assert.equal(servicesTsx.includes("key={`models-${activeVendor}`}"), true);
  assert.equal(servicesTsx.includes("key={activeVendor}"), false);
  assert.equal(vendorModelsTsx.includes("model-account-pills"), true);

  const servicesActionsSrc = readGui("state/servicesActions.ts");
  assert.ok(serviceCardSrc.includes("export function ServiceAccountCard("));
  assert.equal(serviceCardSrc.includes("<TokenUsage"), false);
  assert.equal(serviceCardSrc.includes("实时"), false);
  assert.equal(serviceCardSrc.includes("updateServiceAccount"), true);
  assert.equal(serviceCardSrc.includes("selfCheckServiceAccount"), true);
  assert.equal(servicesActionsSrc.includes("api.updateAccount"), true);
  assert.equal(servicesActionsSrc.includes("api.selfCheckAccount"), true);

  assert.equal(networkTsx.includes("仅添加到列表"), true);
  assert.equal(networkTsx.includes("保存并设为默认"), true);
  // The proxy picker shows names only: no native <select> spelling out addresses, IPs or user names.
  assert.equal(networkTsx.includes("<select"), false);
  assert.equal(networkTsx.includes("maskProxyUrl"), false);
  assert.equal(networkTsx.includes("shortProxyAddress"), false);
  assert.equal(networkTsx.includes("proxyName"), true);
  assert.equal(networkTsx.includes("<ProxyPicker"), true);
  assert.match(networkTsx, /<SettingRow label="添加代理" control=/);
  assert.match(networkTsx, /customProxies\.map\(\(c\) => \(\s*<SettingRow key=\{c.value\}/);
  assert.match(networkTsx, /<span>\{proxyName\(c\)\}<\/span>/);
  assert.match(networkTsx, /onClick=\{\(\) => void removeCustomProxy\(c.value\)\}/);
});

test("CLI diagnostics follow shared settings rows and Network retains account identity", () => {
  const cliSectionTsx = readGui("views/services/VendorCliSection.tsx");
  const networkTsx = readGui("views/Network.tsx");
  const networkCss = readGui("views/Network.module.css");
  const entryTs = readFileSync(join(repoRoot, "packages/protocol/bindings/AccountNetworkEntry.ts"), "utf8");

  const modelNameIdx = cliSectionTsx.indexOf('<SettingRow', cliSectionTsx.indexOf("const canInstall"));
  const cliActionsIdx = cliSectionTsx.indexOf('control={', modelNameIdx);
  const selfCheckIdx = cliSectionTsx.indexOf("<SelfCheckStatus", modelNameIdx);
  assert.ok(modelNameIdx !== -1 && cliActionsIdx !== -1 && selfCheckIdx > cliActionsIdx);
  assert.match(cliSectionTsx, /value=\{cli.installed \? \{ kind: "mono", text:/);
  assert.match(networkCss, /\.cli-done\)\s*\{[^}]*overflow-wrap:\s*anywhere;/);
  assert.match(networkCss, /\.cli-check-result\)\s*\{[^}]*overflow-wrap:\s*anywhere;/);
  assert.match(networkCss, /\.net-pick \.net-choice-name\)\s*\{[^}]*overflow-wrap:\s*anywhere;/);

  assert.equal(networkTsx.includes("network-switch"), false);
  assert.equal(networkTsx.includes("network-guard-item"), false);
  assert.equal(networkTsx.includes("toggle ${enabled"), true);
  assert.equal(networkTsx.includes("acc.email"), true);
  assert.equal(networkTsx.includes("acc.plan"), true);
  assert.equal(networkTsx.includes("acc.logged_in"), true);

  assert.equal(entryTs.includes("email?: string"), true);
  assert.equal(entryTs.includes("plan?: string"), true);
  assert.equal(entryTs.includes("logged_in?: boolean"), true);
});

test("Settings proxy label/status, decoupled model selection, and install lifecycle guards", () => {
  const servicesSettingsTsx = readGui("views/settings/ServicesSettingsPage.tsx");
  assert.equal(servicesSettingsTsx.includes('label: "代理"'), true);
  assert.equal(servicesSettingsTsx.includes('label: "网络"'), false);
  assert.equal(servicesSettingsTsx.includes('"代理已开"'), false);

  const vendorModelsTsx = readGui("views/services/VendorModelsSection.tsx");
  assert.equal(vendorModelsTsx.includes("全部开启"), true);
  assert.equal(vendorModelsTsx.includes("全部关闭"), true);
  assert.equal(vendorModelsTsx.includes("刷新模型"), true);
  assert.equal(vendorModelsTsx.includes("至少要留一个模型"), false);
  assert.equal(vendorModelsTsx.includes("只留第一个"), false);

  const cliSectionTsx = readGui("views/services/VendorCliSection.tsx");
  assert.equal(cliSectionTsx.includes("isInstalling"), true);
  assert.equal(cliSectionTsx.includes("dismissInstallJob"), true);
});

test("Hub product copy replaces 主机 on connection surfaces and keeps admin gates", () => {
  const devices = readGui("views/Devices.tsx");
  const guidePage = readGui("features/connection/HostGuidePage.tsx");
  const guide = readGui("features/connection/HostGuide.tsx");
  const pool = readGui("features/connection/HostPoolCard.tsx");
  const switcher = readGui("features/hosts/HostSwitcher.tsx");
  const row = readGui("views/DeviceRow.tsx");

  assert.equal(devices.includes("当前 Hub"), true);
  assert.equal(devices.includes("连接的客户端"), true);
  assert.equal(devices.includes("通过下方「共享 Hub」邀请客户端连接当前 Hub。"), true);
  assert.equal(devices.includes("disabled={!!refused}"), true);
  assert.equal(devices.includes("管理员权限"), true);
  assert.equal(guidePage.includes("共享 Hub（"), true);
  assert.equal(guide.includes("为该 Hub 生成配对码，供其他客户端连接。需要管理员权限。"), true);
  assert.match(guide, /value: "admin", label: "管理"/);
  assert.match(guide, /value=\{inviteLevel\}[\s\S]*onChange=\{onInviteLevelChange\}/);
  assert.match(readGui("ui/Segmented.tsx"), /aria-pressed=\{value === option.value\}/);
  assert.equal(pool.includes("已连接 Hub 服务"), true);
  assert.equal(pool.includes("连接新 Hub"), true);
  assert.equal(switcher.includes("切换 Hub"), true);
  assert.equal(row.includes("当前客户端"), true);
  assert.equal(row.includes("离线"), true);
});

test("Hub settings show concise statuses and open explanatory details on demand", () => {
  const devices = readGui("views/Devices.tsx");
  const row = readGui("views/DeviceRow.tsx");
  const guide = readGui("features/connection/HostGuide.tsx");
  const settingRow = readGui("ui/SettingRow.tsx");
  assert.match(devices, /role="status">需要管理员权限<\/span>/);
  assert.match(devices, /<InfoTip[^>]*text=\{`需要管理员权限才能修改 Hub 名称或吊销客户端（\$\{refused\}）/);
  assert.match(devices, /<InfoTip text="留空恢复默认机器名。"/);
  assert.match(row, /<InfoTip[^>]*label=\{`\$\{device.name\} 时间信息`\}/);
  assert.doesNotMatch(row, /className="setting-hint" title=.*(?:创建于|最后在线)/);
  assert.match(guide, /<Field label="中继地址" hint="留空使用公共中继。">/);
  assert.match(guide, /className="chip small warn">仅限局域网<\/span>/);
  assert.match(guide, /className="setting-hint danger">\{words.detail\}<\/div>/);
  assert.doesNotMatch(guide, /中继连接中，仅限局域网。|配对码已过期，请重新生成。/);
  assert.doesNotMatch(settingRow, /monoHint|hint\??:/);
  assert.match(settingRow, /kind: "mono"; text: string/);
  assert.match(settingRow, /descriptionTip && <InfoTip text=\{descriptionTip\}/);
});

test("Settings uses 连接与Hub naming, flush-left natural drag nav (no collapse button), font-size controls, and hidden mobile back button on desktop", () => {
  const settingsTsx = readGui("views/Settings.tsx");
  const settingsCss = readGui("views/Settings.module.css");
  const prefsTsx = readGui("views/settings/PreferencesPage.tsx");
  const appShellCss = readGui("app/AppShell.module.css");

  assert.equal(settingsTsx.includes('label: "连接与Hub"'), true);
  assert.equal(settingsTsx.includes('label: "我的连接"'), true);
  assert.equal(settingsTsx.includes('label: "我的Hub"'), true);
  for (const banned of ["主机与设备", "主机与连接", "当前主机与设备", "收起分类", "navToggle", "navExpand", "PanelLeftClose", "PanelLeftOpen"]) {
    assert.equal(settingsTsx.includes(banned), false, `Settings.tsx must not contain "${banned}"`);
  }
  assert.equal(settingsCss.includes("justify-content: center"), false, "Settings.module.css must keep nav flush-left without centered dead void");
  assert.equal(appShellCss.includes("button.ca-only-narrow.icon"), true, "AppShell.module.css must beat button.icon specificity on desktop wide screens");
  const mainTsx = readGui("main.tsx");
  const appImportIdx = mainTsx.indexOf('import { App } from "./App"');
  assert.ok(appImportIdx > 0, "main.tsx must import App");
  for (const sheet of ["./styles/tokens.css", "./styles/base.css", "./styles/frame.css", "./styles/pages.css"]) {
    const idx = mainTsx.indexOf(`import "${sheet}"`);
    assert.ok(idx >= 0 && idx < appImportIdx, `Global stylesheet ${sheet} must load before App CSS modules in main.tsx`);
  }
  assert.equal(prefsTsx.includes("字体大小"), true);
  assert.equal(prefsTsx.includes("FONT_SIZES"), true);
});

test("project folders offer direct Cursor-style + new chat button without nested buttons", () => {
  const headerTsx = readGui("features/conversation-list/GroupHeader.tsx");
  const listTsx = readGui("features/conversation-list/ConversationList.tsx");
  const pageTsx = readGui("features/conversation-list/ConversationListPage.tsx");

  assert.equal(headerTsx.includes("data-no-drag"), true);
  assert.equal(headerTsx.includes("Plus"), true);
  assert.equal(listTsx.includes("onNewInGroup"), true);
  assert.equal(pageTsx.includes("openNewInProject"), true);
});

test("1-on-1 chat replies omit redundant per-turn avatar and speaker name header", () => {
  const turnRowTsx = readGui("features/session/TurnRow.tsx");
  const sessionCss = readGui("features/session/Session.module.css");
  const pagesCss = readGui("styles/pages.css");

  assert.equal(turnRowTsx.includes("ca-chat-by"), false);
  assert.equal(turnRowTsx.includes("<Avatar"), false);
  assert.equal(turnRowTsx.includes("useSpeakerName"), false);
  assert.equal(sessionCss.includes(".chatBy"), false);
  assert.equal(/^\.author\s*\{/m.test(pagesCss), false);
});

test("session prose supports KaTeX math blocks/inline and smooth streaming without layout-thrash scrolling", () => {
  const proseTsx = readGui("ui/Prose.tsx");
  const streamTsx = readGui("features/session/ConversationStream.tsx");
  const scrollOwner = readGui("features/session/scrollConversation.ts");
  const liveStatusTsx = readGui("features/session/LiveStatus.tsx");
  const hubStreamRs = readFileSync(join(repoRoot, "crates/hub/src/runtime/stream_coalesce.rs"), "utf8");

  assert.equal(proseTsx.includes("MathFormula"), true);
  assert.equal(proseTsx.includes("splitStableMarkdown"), true);
  assert.match(scrollOwner, /observer\.observe\(el\)/);
  assert.match(scrollOwner, /observer\.observe\(inner\)/);
  assert.match(streamTsx, /useConversationScroll\(/);
  assert.match(streamTsx, /ref=\{ref\}/);
  assert.match(streamTsx, /ref=\{innerRef\}/);
  assert.match(streamTsx, /onScroll=\{onScroll\}/);
  assert.match(streamTsx, /onScrollEnd=\{onScrollEnd\}/);
  assert.match(scrollOwner, /el\.addEventListener\("wheel", wheel, \{ passive: false \}\)/);
  assert.match(scrollOwner, /el\.removeEventListener\("wheel", wheel\)/);
  assert.doesNotMatch(streamTsx, /onWheel=|addEventListener\("wheel"/);
  assert.match(streamTsx, /onTouchMove=\{onTouchMove\}/);
  assert.match(streamTsx, /onKeyDown=\{onKeyDown\}/);
  assert.match(streamTsx, /onPointerDownCapture=\{onPointerDown\}/);
  assert.match(readGui("features/session/StreamLayout.module.css"), /\.convo\[data-following\]\s*\{\s*overflow-anchor:\s*none;/);
  assert.doesNotMatch(streamTsx, /ResizeObserver|scrollTop|ScrollAnchor|sessionScroll/);
  assert.doesNotMatch(readGui("lib/autoHeight.ts"), /\.convo|scrollTop|keepScroll/);
  assert.equal(liveStatusTsx.includes("useLayoutEffect"), false);

  const flushMatch = /const FLUSH_INTERVAL:\s*Duration\s*=\s*Duration::from_millis\((\d+)\)/.exec(hubStreamRs);
  assert.ok(flushMatch, "expected FLUSH_INTERVAL in crates/hub/src/runtime/stream_coalesce.rs");
  assert.ok(Number(flushMatch[1]) <= 50, `FLUSH_INTERVAL should be <= 50ms for smooth streaming, got ${flushMatch[1]}ms`);
});

test("user message bubble and assistant code blocks use distinct surface tokens", () => {
  const pagesCss = readGui("styles/pages.css");
  const proseCss = readGui("styles/prose.css");
  const tokensCss = readGui("styles/tokens.css");
  assert.equal(tokensCss.includes("--color-user-bubble:"), true);
  assert.equal(tokensCss.includes("--color-code-bg:"), true);
  assert.equal(/\.bubble\s*\{[^}]*background:\s*var\(--color-user-bubble\)/.test(pagesCss), true);
  assert.equal(/\.prose pre\s*\{[^}]*background:\s*var\(--color-code-bg\)/.test(proseCss), true);
});

test("segmented controls own their track and button geometry", () => {
  const pagesCss = readGui("styles/pages.css");
  const connectionCss = readGui("features/connection/Connection.module.css");
  assert.match(pagesCss, /\.segmented\s*\{[^}]*grid-auto-flow:\s*column;/);
  assert.match(pagesCss, /\.segmented\s*\{[^}]*flex:\s*none;/);
  assert.doesNotMatch(pagesCss, /\.(?:setting-line|form)[^{}]*\.segmented/);
  assert.doesNotMatch(connectionCss, /\.guideActions\s+button\b/);
  assert.match(connectionCss, /\.guideActions\s*\{[^}]*flex-wrap:\s*wrap;/);
  assert.match(connectionCss, /\.guideActions\s*>\s*button\s*\{/);
  assert.doesNotMatch(readGui("features/connection/HostGuide.tsx"), /setting-line[^\n]*guideLine/);
});

test("the current Hub card owns its surface and fenced prose owns its padding", () => {
  const devices = readGui("views/Devices.tsx");
  const settingsCss = readGui("views/Settings.module.css");
  assert.match(devices, /className=\{`setting-card \$\{settingsStyles\.hubCard\}/);
  assert.doesNotMatch(settingsCss, /\.hubRow\b/);
  assert.doesNotMatch(settingsCss, /\.hubCard\s*\{[^}]*overflow:\s*hidden/);
  assert.match(readGui("styles/prose.css"), /\.prose pre\s*\{[^}]*padding:\s*var\(--space-2\) var\(--space-3\);/);
  for (const file of walkFiles(srcDir).filter((path) => path.endsWith(".css") && path !== join(srcDir, "styles/prose.css"))) {
    const css = readFileSync(file, "utf8");
    assert.doesNotMatch(css, /\.prose[^{}]*\bpre\b[^{}]*\{[^}]*\bpadding(?:-[\w-]+)?\s*:/, file);
  }
});

test("Home and session use the single composer surface and expose setup progressively", () => {
  const home = readGui("features/home/HomeComposer.tsx");
  const session = readGui("features/session/SessionComposer.tsx");
  const shared = readGui("ui/Composer.tsx");
  const homeCss = readGui("features/home/Home.module.css");
  const sessionCss = readGui("features/session/Session.module.css");

  assert.match(home, /import .*Composer.* from "..\/..\/ui\/Composer"/);
  assert.match(session, /import .*Composer.* from "..\/..\/ui\/Composer"/);
  assert.match(home, /<Composer\s/);
  assert.match(session, /<ComposerCard\s/);
  assert.doesNotMatch(home + session, /<textarea\b|<HeldFiles\b|useAutoHeight\(/);
  assert.match(shared, /<textarea[\s\S]*rows=\{1\}/);
  assert.match(shared, /useAutoHeight\(inputRef, 240, \[value\]\)/);
  assert.match(shared, /<HeldFiles files=\{files.held\} onRemove=\{files.remove\}/);
  assert.match(shared, /menus.some\(\(menu\) => menu.onKeyDown\(event\)\)/);
  assert.match(session, /<ModelEffortPicks agent=\{agent\}/);
  assert.doesNotMatch(home + session, /variant=\{narrow|compact=\{narrow/);
  assert.match(home, /\{contextOpen && \(\s*<div[^>]*className=\{styles.contextPanel\}/);
  assert.match(home, /aria-expanded=\{contextOpen\}/);
  assert.doesNotMatch(home, /contextOpen \|\| teamMode|trailing=\{!teamMode/);
  assert.match(home, /data-workspace-required=\{workspaceRequired \|\| undefined\}/);
  assert.match(home, /\{teamMode && optionsOpen && \(\s*<HomeWorkOptions/);
  assert.doesNotMatch(readGui("features/home/HomePage.tsx"), /HomeWorkOptions/);
  assert.doesNotMatch(readGui("features/home/HomeHero.tsx"), /BrandMark|CrossAgents/);
  assert.match(home, /aria-pressed=\{teamMode\}/);
  assert.match(home, /ctrl.setMode\(teamMode \? "chat" : "run"\)/);
  assert.doesNotMatch(homeCss, /\.home-composer\b|\.modeRow\b|\.modelPick\b/);
  assert.doesNotMatch(sessionCss, /\.composerBarChips\b|\.composerBarActions\b|\.moreMenu\b|\.ticks\b/);
});

test("Conversation sidebar uses compact Cursor-style single-line rows with fade mask and folder-chevron morph", () => {
  const rowTsx = readGui("features/conversation-list/ConversationRow.tsx");
  const rowCss = readGui("features/conversation-list/ConversationRow.module.css");
  const headerCss = readGui("features/conversation-list/GroupHeader.module.css");

  assert.equal(rowTsx.includes("styles.sub"), false, "ConversationRow must stay single-line without noisy second subtitle line");
  assert.equal(rowTsx.includes("styles.idleDot"), true);
  assert.equal(rowCss.includes("mask-image"), true);
  assert.equal(headerCss.includes(".folderIcon"), true);
  assert.equal(headerCss.includes(".chevronIcon"), true);
});

test("SessionComposer keeps shortcut hints in hover tooltip without jumping bottom hint row", () => {
  const composerTsx = readGui("features/session/SessionComposer.tsx");
  const pagesCss = readGui("styles/pages.css");

  assert.equal(composerTsx.includes('className="composer-hint"'), false);
  assert.equal(/^\.composer-hint\s*\{/m.test(pagesCss), false);
});

test("File viewer lets users choose which app opens a file (OpenWithMenu + list_open_apps)", () => {
  const viewerTsx = readGui("features/files/FileViewerPage.tsx");
  const headerTsx = readGui("features/files/FilesPaneHeader.tsx");
  const openWithTsx = readGui("features/files/OpenWithMenu.tsx");
  const bridgeTs = readGui("tauriBridge.ts");

  assert.equal(viewerTsx.includes("OpenWithMenu"), true);
  assert.equal(headerTsx.includes("OpenWithMenu"), true);
  assert.equal(openWithTsx.includes("打开方式"), true);
  assert.equal(bridgeTs.includes('"list_open_apps"'), true);
});

test("CodePreview supports VS Code-style code folding and FileViewer floats non-blockingly with drag and resize", () => {
  const codeTsx = readGui("features/files/CodePreview.tsx");
  const viewerTsx = readGui("features/files/FileViewerPage.tsx");
  const viewerCss = readGui("features/files/FileViewer.module.css");

  assert.equal(codeTsx.includes("computeFoldRanges"), true);
  assert.equal(codeTsx.includes("hiddenLinesForFolds"), true);
  assert.equal(viewerTsx.includes("startDrag"), true);
  assert.equal(viewerTsx.includes("startResize"), true);
  assert.equal(viewerCss.includes("pointer-events: none"), true);
});

test("ConversationStream persists and restores scroll position across session switches", () => {
  const scrollOwner = readGui("features/session/scrollConversation.ts");
  assert.equal(scrollOwner.includes("sessionScroll.save"), true);
  assert.equal(scrollOwner.includes("sessionScroll.load"), true);
  assert.equal(scrollOwner.includes("sessionScroll.resolveTop"), true);
});

test("WorkView scrolls to [data-round], TaskDetail has no ???? placeholders, and PlanDock allows child-focus shortcuts", () => {
  const workTsx = readGui("views/Work.tsx");
  const notesTsx = readGui("features/session/ConversationNotes.tsx");
  assert.equal(notesTsx.includes('"data-round"'), true);
  assert.equal(workTsx.includes("[data-round="), true);
  assert.equal(workTsx.includes("getElementById(`round-${roundId}`)"), false);

  const taskDetailTsx = readGui("features/session/RunSideTaskDetail.tsx");
  assert.equal(taskDetailTsx.includes("<summary>执行结果</summary>"), true);

  for (const f of walkFiles(srcDir)) {
    if (!/\.(ts|tsx)$/.test(f) || /\.test\.tsx?$/.test(f)) continue;
    const text = readFileSync(f, "utf8");
    assert.equal(/\?{4,}/.test(text), false, `${f} must not contain ???? placeholder copy`);
  }

  const planDockTsx = readGui("features/session/PlanDock.tsx");
  assert.equal(planDockTsx.includes("e.target !== e.currentTarget"), false);
  assert.equal(planDockTsx.includes("input, textarea, select"), true);

  const homeSubmitTs = readGui("features/home/useHomeSubmit.ts");
  assert.equal(homeSubmitTs.includes("onFailure"), true);
  assert.equal(homeSubmitTs.includes("api.deleteAgent"), true);

  assert.equal(existsSync(join(srcDir, "views/useRailResize.ts")), false);
});

test("Round 4 UX/domain guards: ban window.confirm, Run.in_place, and unguarded autoFocus", () => {
  for (const f of walkFiles(srcDir)) {
    if (!/\.(ts|tsx)$/.test(f) || /\.test\.tsx?$/.test(f)) continue;
    const text = readFileSync(f, "utf8");
    assert.equal(/\bwindow\.confirm\s*\(/.test(text), false, `${f} must not call blocking window.confirm()`);
    assert.equal(/\.in_place\b/.test(text), false, `${f} must not read deprecated Run.in_place (use lib/runMode.ts)`);
    if (f.endsWith(".tsx")) {
      assert.equal(/<[a-zA-Z][^>]*\bautoFocus(?!\s*=)/.test(text), false, `${f} must guard autoFocus against touch input`);
      assert.equal(/\bautoFocus=\{true\}/.test(text), false, `${f} must not hardcode autoFocus={true}`);
    }
  }
});


test("conversation presentation uses the canonical receipt, pending snapshot and persisted seq anchors", () => {
  const row = readGui("features/session/TurnRow.tsx");
  const item = readGui("features/session/ConversationItem.tsx");
  const view = readGui("features/session/sessionViewModel.ts");
  const queue = readGui("features/session/QueuePanel.tsx");
  const scroll = readGui("features/session/scrollConversation.ts");
  const data = readGui("features/session/useSessionData.ts");
  assert.match(row, /data-receipt=\{receipt\.message_id\}/);
  assert.match(row, /data-turn=\{turn\.message_id\}/);
  assert.match(row, /data-entry=\{String\(turn\.seq\)\}/);
  assert.match(item, /receiptOf\(transcript, item\.message_id\)/);
  assert.match(view, /pendingReceipts\(transcript\)/);
  assert.match(queue, /data-queue-count=\{delivery\.queued\}/);
  assert.match(scroll, /node\.dataset\.entry/);
  assert.match(data, /useOutbox\(agentId, transcript\)/);
  assert.doesNotMatch(row, /turn\.(input|sent_at|from|withdrawn|queued_reason)/);
});

test("diagnostic entry points use the shared disclosure and preserve domain-provided detail", () => {
  const disclosure = readGui("ui/DetailDisclosure.tsx");
  assert.match(disclosure, /<CopyButton text=\{text\}/);
  assert.match(disclosure, /data-detail-text/);
  assert.doesNotMatch(disclosure, /lib\/errors|@bindings/);
  const css = readGui("ui/DetailDisclosure.module.css");
  assert.match(css, /overflow:\s*auto/);
  assert.match(css, /overflow-wrap:\s*anywhere/);
  for (const file of [
    "features/session/TimelineNotice.tsx", "features/session/ModelPick.tsx",
    "features/session/RunSideNeeds.tsx", "features/session/RunSideProgress.tsx",
    "features/session/SessionHeaderTitle.tsx", "ui/TaskRowPicks.tsx",
    "ui/Handoff.tsx", "ui/MermaidBlock.tsx", "ui/Badges.tsx", "views/Quota.tsx",
    "views/services/ServiceAccountCard.tsx",
  ]) assert.match(readGui(file), /DetailDisclosure/, file);
  assert.doesNotMatch(readGui("views/services/VendorCliSection.tsx"), /title=\{\[health.word, check.detail/);
});
