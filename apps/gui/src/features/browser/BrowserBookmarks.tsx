// Props-only local Chrome/Edge bookmark strip with folder dropdowns.

import { useEffect, useRef, useState } from "react";
import type { BookmarkEntry } from "../../bridge";
import { Icon } from "../../components";
import styles from "./Browser.module.css";

export type BrowserBookmarksProps = {
  entries: BookmarkEntry[];
  onOpenUrl: (url: string) => void;
};

export function BrowserBookmarks({ entries, onOpenUrl }: BrowserBookmarksProps) {
  const [openFolder, setOpenFolder] = useState<string | null>(null);
  const stripRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!openFolder) return;
    const onPointerDown = (e: PointerEvent) => {
      if (!stripRef.current?.contains(e.target as Node)) setOpenFolder(null);
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpenFolder(null);
    };
    document.addEventListener("pointerdown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("pointerdown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [openFolder]);

  if (entries.length === 0) return null;

  const pick = (url: string) => {
    setOpenFolder(null);
    onOpenUrl(url);
  };

  return (
    <div ref={stripRef} className={styles.bookmarks} role="toolbar" aria-label="本机 Chrome 收藏夹">
      {entries.map((item) =>
        item.kind === "url" ? (
          <button
            key={item.id}
            type="button"
            className={styles.bmItem}
            title={`${item.name}\n${item.url}`}
            onClick={() => pick(item.url)}
          >
            {item.name}
          </button>
        ) : (
          <div key={item.id} className={styles.bmFolderWrap}>
            <button
              type="button"
              className={`${styles.bmItem} ${openFolder === item.id ? styles.bmItemOn : ""}`}
              title={`文件夹：${item.name}`}
              aria-expanded={openFolder === item.id}
              onClick={() => setOpenFolder(openFolder === item.id ? null : item.id)}
            >
              <Icon name="folder" size={12} />
              <span>{item.name}</span>
            </button>
            {openFolder === item.id && (
              <div className={styles.bmMenu} role="menu">
                {item.children.map((child) => (
                  <button
                    key={child.id}
                    type="button"
                    role="menuitem"
                    className={styles.bmMenuItem}
                    title={child.url}
                    onClick={() => pick(child.url)}
                  >
                    <span className={styles.bmMenuName}>{child.name}</span>
                    <span className={styles.bmMenuUrl}>{child.url}</span>
                  </button>
                ))}
              </div>
            )}
          </div>
        ),
      )}
    </div>
  );
}
