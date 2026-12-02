// Props-only browser navigation bar, address input, external open action, and Chrome bridge popover.

import { useEffect, useRef, useState } from "react";
import type { ChromeBridgeStatus } from "../../browserBridge";
import { Icon } from "../../ui/Marks";
import { writeClipboard } from "../../lib/clipboard";
import { useAutoFocus } from "../../platform/input";
import { Button } from "../../ui/Button";
import { Dot } from "../../ui/Dot";
import styles from "./Browser.module.css";
import type { NavAction } from "./historyModel";
import { addressBarValue, hostLabel, isExternalHttpUrl } from "./model";

export type BrowserToolbarProps = {
  url: string;
  loading: boolean;
  canBack: boolean;
  canForward: boolean;
  focusBar: boolean;
  chromeState: ChromeBridgeStatus | null;
  onFocusHandled: () => void;
  onNavigate: (url: string) => void;
  onStep: (action: NavAction) => void;
  onStop: () => void;
  onOpenExternal: (url: string) => void;
  onActivateChromeTab: (tab: string) => void;
  onOpenExtensionFolder: () => void;
};

export function BrowserToolbar({
  url,
  loading,
  canBack,
  canForward,
  focusBar,
  chromeState,
  onFocusHandled,
  onNavigate,
  onStep,
  onStop,
  onOpenExternal,
  onActivateChromeTab,
  onOpenExtensionFolder,
}: BrowserToolbarProps) {
  const [draft, setDraft] = useState(() => addressBarValue(url));
  const typingRef = useRef(false);
  const [chromeOpen, setChromeOpen] = useState(false);
  const [copiedExtUrl, setCopiedExtUrl] = useState(false);
  const chromeWrapRef = useRef<HTMLDivElement>(null);
  const canAutoFocus = useAutoFocus(focusBar);

  useEffect(() => {
    if (!typingRef.current) setDraft(addressBarValue(url));
  }, [url]);

  useEffect(() => {
    if (!chromeOpen) return;
    const onPointerDown = (e: PointerEvent) => {
      if (!chromeWrapRef.current?.contains(e.target as Node)) setChromeOpen(false);
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") setChromeOpen(false);
    };
    document.addEventListener("pointerdown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [chromeOpen]);

  const canExternal = isExternalHttpUrl(url);

  const openFromPopover = (nextUrl: string) => {
    setChromeOpen(false);
    onNavigate(nextUrl);
  };

  const copyExtensionsUrl = async () => {
    try {
      await writeClipboard("chrome://extensions");
      setCopiedExtUrl(true);
      setTimeout(() => setCopiedExtUrl(false), 1500);
    } catch {
      // Ignore clipboard permission errors.
    }
  };

  return (
    <div className={styles.bar}>
      <button
        type="button"
        className={styles.iconBtn}
        disabled={!canBack}
        title={canBack ? "后退" : "没有上一页"}
        aria-label="后退"
        onClick={() => onStep("back")}
      >
        <Icon name="back" size={14} />
      </button>
      <button
        type="button"
        className={styles.iconBtn}
        disabled={!canForward}
        title={canForward ? "前进" : "没有下一页"}
        aria-label="前进"
        onClick={() => onStep("forward")}
      >
        <Icon name="forward" size={14} />
      </button>
      {loading ? (
        <button type="button" className={styles.iconBtn} title="停止加载" aria-label="停止加载" onClick={onStop}>
          <Icon name="close" size={13} />
        </button>
      ) : (
        <button type="button" className={styles.iconBtn} title="刷新" aria-label="刷新" onClick={() => onStep("reload")}>
          <Icon name="reload" size={14} />
        </button>
      )}
      <span className={styles.globe} aria-hidden="true">
        <Icon name="globe" size={13} />
      </span>
      <input
        className={styles.urlInput}
        value={draft}
        spellCheck={false}
        autoCapitalize="off"
        autoComplete="off"
        placeholder="输入网址，回车打开"
        aria-label="地址栏"
        autoFocus={canAutoFocus}
        onFocus={() => {
          onFocusHandled();
          typingRef.current = true;
        }}
        onBlur={() => {
          typingRef.current = false;
        }}
        onChange={(e) => setDraft(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            typingRef.current = false;
            onNavigate(draft);
          } else if (e.key === "Escape") {
            typingRef.current = false;
            setDraft(addressBarValue(url));
          }
        }}
      />
      {loading && <span className={styles.loading}>加载中…</span>}
      {canExternal && (
        <button
          type="button"
          className={styles.toolBtn}
          title="在系统默认浏览器（Chrome）中打开当前网址"
          onClick={() => onOpenExternal(url)}
        >
          外部打开
        </button>
      )}
      <div ref={chromeWrapRef} className={styles.chromeWrap}>
        <button
          type="button"
          className={`${styles.toolBtn} ${chromeState?.connected ? styles.chromeConnected : ""} ${chromeOpen ? styles.toolBtnActive : ""}`}
          title={
            chromeState?.connected
              ? `已连接本机 Chrome（${chromeState.tabs.length} 个标签页，复用完整 Cookie 与插件）`
              : "连接本机真 Chrome（复用已登录 Cookie、扩展插件与标签页）"
          }
          aria-expanded={chromeOpen}
          onClick={() => setChromeOpen(!chromeOpen)}
        >
          <Dot status={chromeState?.connected ? "ok" : "idle"} label={chromeState?.connected ? "已连接" : "未连接"} />
          <span>{chromeState?.connected ? `Chrome · ${chromeState.tabs.length}` : "Chrome"}</span>
        </button>
        {chromeOpen && (
          <div className={styles.chromePopover} role="dialog" aria-label="本机 Chrome 桥接">
            <div className={styles.chromeHead}>
              <strong>{chromeState?.connected ? "本机 Chrome 已连接" : "连接本机真 Chrome"}</strong>
              <button
                type="button"
                className={styles.iconBtn}
                onClick={() => setChromeOpen(false)}
                aria-label="关闭"
              >
                <Icon name="close" size={12} />
              </button>
            </div>
            {chromeState?.connected ? (
              <>
                <p className={styles.chromeNote}>
                  可直接使用 Chrome 已登录的标签页。Agent 可通过 <code>chrome:&lt;id&gt;</code> 操作：
                </p>
                <ul className={styles.chromeTabs}>
                  {chromeState.tabs.map((t) => (
                    <li key={t.tab} className={styles.chromeTab}>
                      <button
                        type="button"
                        className={styles.chromeTabTitleBtn}
                        title={`${t.title}\n${t.url}\n点击在内置浏览器打开`}
                        onClick={() => openFromPopover(t.url)}
                      >
                        <span className={styles.chromeTabTitle}>{t.title}</span>
                        {t.active && <span className={styles.chromeActiveTag}>当前</span>}
                      </button>
                      <div className={styles.chromeTabSub}>
                        <span className={styles.chromeTabMeta} title={t.url}>
                          {hostLabel(t.url)} · <code>{t.tab}</code>
                        </span>
                        <div className={styles.chromeTabActions}>
                          <button type="button" className={styles.linkBtn} onClick={() => openFromPopover(t.url)}>
                            内置打开
                          </button>
                          <button
                            type="button"
                            className={styles.linkBtn}
                            title="激活外部 Chrome 窗口并切换到该标签页"
                            onClick={() => {
                              setChromeOpen(false);
                              onActivateChromeTab(t.tab);
                            }}
                          >
                            唤起 Chrome
                          </button>
                        </div>
                      </div>
                    </li>
                  ))}
                  {chromeState.tabs.length === 0 && (
                    <li className={styles.emptyText}>当前没有打开的普通网页标签。</li>
                  )}
                </ul>
              </>
            ) : (
              <div className={styles.chromeGuide}>
                <p>
                  通过伴生扩展桥接你正在运行的真 Chrome，无需重启浏览器即可复用全部 Cookie、插件与已打开标签：
                </p>
                <ol className={styles.chromeSteps}>
                  <li>点下方「打开扩展目录」，复制或记住该文件夹路径。</li>
                  <li>
                    在 Chrome 地址栏打开 <code>chrome://extensions</code>，开启右上角「开发者模式」，点「加载已解压的扩展程序」选中该目录即可。
                  </li>
                </ol>
                <div className={styles.chromeActions}>
                  <Button variant="primary" size="sm" onClick={onOpenExtensionFolder}>
                    打开扩展目录
                  </Button>
                  <Button variant="ghost" size="sm" onClick={() => void copyExtensionsUrl()}>
                    {copiedExtUrl ? "已复制地址" : "复制 chrome://extensions"}
                  </Button>
                </div>
              </div>
            )}
          </div>
        )}
      </div>
    </div>
  );
}
