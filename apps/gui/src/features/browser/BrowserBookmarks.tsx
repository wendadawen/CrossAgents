// Props-only local Chrome/Edge bookmark strip with folder dropdowns.

import { useRef, useState } from "react";
import type { BookmarkEntry } from "../../browserBridge";
import { Icon } from "../../ui";
import { Menu, type MenuItem } from "../../ui/Menu";
import styles from "./Browser.module.css";

export type BrowserBookmarksProps = {
  entries: BookmarkEntry[];
  onOpenUrl: (url: string) => void;
};

export function BrowserBookmarks({ entries, onOpenUrl }: BrowserBookmarksProps) {
  const [openFolder, setOpenFolder] = useState<string | null>(null);
  const activeAnchorRef = useRef<HTMLButtonElement | null>(null);

  if (entries.length === 0) return null;

  const activeFolder = entries.find((item) => item.kind === "folder" && item.id === openFolder);
  const folderItems: MenuItem[] =
    activeFolder?.kind === "folder"
      ? activeFolder.children.map((child) => ({
          key: child.id,
          label: child.name,
          sub: child.url,
          subDir: "ltr",
          tip: child.url,
          onSelect: () => onOpenUrl(child.url),
        }))
      : [];

  return (
    <div className={styles.bookmarks} role="toolbar" aria-label="本机 Chrome 收藏夹">
      {entries.map((item) =>
        item.kind === "url" ? (
          <button
            key={item.id}
            type="button"
            className={styles.bmItem}
            title={`${item.name}\n${item.url}`}
            onClick={() => {
              setOpenFolder(null);
              onOpenUrl(item.url);
            }}
          >
            {item.name}
          </button>
        ) : (
          <div key={item.id} className={styles.bmFolderWrap}>
            <button
              type="button"
              className={`${styles.bmItem} ${openFolder === item.id ? styles.bmItemOn : ""}`}
              title={`文件夹：${item.name}`}
              aria-haspopup="menu"
              aria-expanded={openFolder === item.id}
              onClick={(e) => {
                if (openFolder === item.id) {
                  setOpenFolder(null);
                } else {
                  activeAnchorRef.current = e.currentTarget;
                  setOpenFolder(item.id);
                }
              }}
            >
              <Icon name="folder" size={12} />
              <span>{item.name}</span>
            </button>
          </div>
        ),
      )}
      {activeFolder?.kind === "folder" && (
        <Menu
          anchorRef={activeAnchorRef}
          items={folderItems}
          onClose={() => setOpenFolder(null)}
          align="start"
          label={activeFolder.name}
        />
      )}
    </div>
  );
}
