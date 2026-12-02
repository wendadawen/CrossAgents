// Built-in browser tab panel: connects a `web:<id>` page to the toolbar, bookmarks,
// takeover status bar, and native child webview viewport (or mock preview).

import { useEffect, useRef } from "react";
import type { WebTab } from "../../state/paneTypes";
import { Button } from "../../ui/Button";
import styles from "./Browser.module.css";
import { BrowserBookmarks } from "./BrowserBookmarks";
import { BrowserToolbar } from "./BrowserToolbar";
import { pageName } from "./model";
import {
  navigatePage,
  stepPage,
  stopPage,
  useBrowserToolbarBridge,
} from "./navigation";
import {
  handBackPage,
  mockBrowser,
  takeOverPage,
  usePage,
  type Page,
} from "./store";

export function BrowserBody({ tab }: { tab: WebTab }) {
  const page = usePage(tab);
  const boxRef = useRef<HTMLDivElement>(null);
  const toolbar = useBrowserToolbarBridge();

  useEffect(() => {
    const native = page?.native;
    const host = boxRef.current;
    if (!native || !host) return;
    return native.attach(host);
  }, [tab, page?.native]);

  if (!page) return <p className={styles.blank}>这个浏览器标签已经关掉了。</p>;

  return (
    <div className={styles.pane}>
      <BrowserToolbar
        key={tab}
        url={page.url}
        loading={page.loading}
        canBack={page.back}
        canForward={page.forward}
        focusBar={page.focusBar}
        chromeState={toolbar.chromeState}
        onFocusHandled={() => {
          page.focusBar = false;
        }}
        onNavigate={(url) => navigatePage(page, url)}
        onStep={(action) => stepPage(page, action)}
        onStop={() => stopPage(page)}
        onOpenExternal={toolbar.openExternal}
        onActivateChromeTab={toolbar.activateChromeTab}
        onOpenExtensionFolder={toolbar.openExtensionFolder}
      />
      <BrowserBookmarks entries={toolbar.bookmarks} onOpenUrl={(url) => navigatePage(page, url)} />
      <ControlBar page={page} />
      {page.problem && (
        <p className={styles.problem} role="alert">
          {page.problem}
        </p>
      )}
      <div className={styles.box} ref={boxRef}>
        {!page.native && <MockPage page={page} />}
      </div>
    </div>
  );
}

function ControlBar({ page }: { page: Page }) {
  const controller = page.controller;
  if (!controller) return null;
  if (controller.kind === "human") {
    return (
      <div className={`${styles.control} ${styles.controlHuman}`} role="status">
        <span>你正接管这个标签：agent 的请求会被拒绝，直到你交还。</span>
        <Button variant="ghost" size="sm" onClick={() => handBackPage(page)}>
          交还
        </Button>
      </div>
    );
  }
  return (
    <div className={styles.control} role="status">
      <span>
        <strong>{controller.agent}</strong> 正在操作
      </span>
      <Button variant="ghost" size="sm" onClick={() => takeOverPage(page)}>
        接管
      </Button>
    </div>
  );
}

function MockPage({ page }: { page: Page }) {
  const shown = mockBrowser()?.page(page.tab);
  return (
    <div className={styles.mock}>
      <article className={styles.mockPage}>
        <h1>{pageName(page)}</h1>
        <p className={styles.mockUrl}>{page.url === "about:blank" ? "新标签页" : page.url}</p>
        {shown?.lines.length ? (
          <ul>
            {shown.lines.map((line, i) => (
              <li key={i}>{line}</li>
            ))}
          </ul>
        ) : (
          <p className={styles.mockHint}>在上面的地址栏输入网址，回车打开。</p>
        )}
      </article>
      <p className={styles.mockNote}>预览模式：这里是示例页面；在 CrossAgents 窗口里显示的是网页本身。</p>
    </div>
  );
}
