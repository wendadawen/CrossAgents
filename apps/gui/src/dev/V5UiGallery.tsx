// `?scenario=v5-ui` in the mock preview: every state of the v5 ui/ components on one page
// (docs/design/v5/README.md §5). `#menu` in the address opens the menu on load.

import { useEffect, useRef, useState, type ReactNode } from "react";
import { Avatar } from "../ui/Avatar";
import { Button, type ButtonVariant } from "../ui/Button";
import { Dot } from "../ui/Dot";
import { IconButton } from "../ui/IconButton";
import { Menu } from "../ui/Menu";
import type { Status } from "../ui/Status";
import { StatusWord } from "../ui/StatusWord";
import { Tooltip } from "../ui/Tooltip";
import styles from "./V5UiGallery.module.css";

const VARIANTS: { key: ButtonVariant; label: string }[] = [
  { key: "primary", label: "主" },
  { key: "secondary", label: "次" },
  { key: "ghost", label: "轻" },
  { key: "danger", label: "危险" },
  { key: "wait", label: "等你" },
];
const STATUSES: Status[] = ["doing", "wait", "ok", "bad", "idle"];

const icon = (d: string) => (
  <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" aria-hidden>
    <path d={d} />
  </svg>
);
const DOTS = icon("M5 12h.01M12 12h.01M19 12h.01");
const PANEL = icon("M4 5h16v14H4zM15 5v14");
const PLUS = icon("M12 5v14M5 12h14");

const FACE =
  "data:image/svg+xml;utf8," +
  encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 28 28"><rect width="28" height="28" fill="steelblue"/><circle cx="14" cy="11" r="5" fill="white"/><rect x="5" y="19" width="18" height="9" rx="4" fill="white"/></svg>');

function Card({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className={styles.card}>
      <h2>{title}</h2>
      {children}
    </section>
  );
}

export function V5UiGallery() {
  const [menuOpen, setMenuOpen] = useState(false);
  const [pressed, setPressed] = useState(true);
  const [last, setLast] = useState("（还没选）");
  const anchor = useRef<HTMLSpanElement>(null);

  useEffect(() => { if (window.location.hash === "#menu") setTimeout(() => setMenuOpen(true), 300); }, []);
  return (
    <div className={styles.page}>
      <div className={styles.title}>v5 基础组件</div>
      <div className={styles.sub}>ui/：Button、IconButton、Menu、Tooltip、StatusWord / Dot、Avatar</div>
      <div className={styles.grid}>
        <Card title="Button：主 / 次 / 轻 / 危险 / 等你 × 默认 / 小 / 禁用">
          {(["default", "sm"] as const).map((size) => (
            <div className={styles.row} key={size}>
              {VARIANTS.map((v) => (
                <Button key={v.key} variant={v.key} size={size}>
                  {v.label}
                </Button>
              ))}
            </div>
          ))}
          <div className={styles.row}>
            {VARIANTS.map((v) => (
              <Button key={v.key} variant={v.key} disabled>
                {v.label}
              </Button>
            ))}
          </div>
        </Card>

        <Card title="IconButton：默认 / 按下（面板开着） / 禁用">
          <div className={styles.row}>
            <IconButton label="新对话">{PLUS}</IconButton>
            <IconButton label="面板" pressed={pressed} onClick={() => setPressed(!pressed)}>
              {PANEL}
            </IconButton>
            <IconButton label="面板（关）" pressed={false}>
              {PANEL}
            </IconButton>
            <IconButton label="不可用" disabled>
              {PLUS}
            </IconButton>
          </div>
        </Card>

        <Card title="Menu：普通项 / 危险项 / 分隔 / 禁用项，键盘上下、Home、End、Esc">
          <div className={styles.row}>
            <span ref={anchor} aria-haspopup="menu" aria-expanded={menuOpen}>
              <Button variant="secondary" onClick={() => setMenuOpen((o) => !o)}>
                打开菜单
              </Button>
            </span>
            <span className={styles.note}>选了：{last}</span>
          </div>
          {menuOpen && (
            <Menu
              anchorRef={anchor}
              align="start"
              onClose={() => setMenuOpen(false)}
              items={[
                { label: "重命名", onSelect: () => setLast("重命名") },
                { label: "移到项目", onSelect: () => setLast("移到项目") },
                { label: "置顶", onSelect: () => setLast("置顶"), disabled: true },
                { kind: "separator" },
                { label: "归档", onSelect: () => setLast("归档") },
                { label: "删除", danger: true, onSelect: () => setLast("删除") },
              ]}
            />
          )}
        </Card>

        <Card title="Tooltip：悬停或聚焦出现">
          <div className={styles.row}>
            <Tooltip text="新对话（⌘N）">
              <IconButton label="新对话">{PLUS}</IconButton>
            </Tooltip>
            <Tooltip text="打开或关闭面板">
              <IconButton label="面板">{PANEL}</IconButton>
            </Tooltip>
            <Tooltip text="更多">
              <IconButton label="更多">{DOTS}</IconButton>
            </Tooltip>
          </div>
        </Card>

        <Card title="StatusWord / Dot：在做（呼吸）/ 等你 / 完成 / 失败 / 灰">
          {STATUSES.map((s) => (
            <div className={styles.row} key={s}>
              <span className={styles.statusRow}>
                <Dot status={s} />
                <StatusWord status={s} />
              </span>
              <StatusWord status={s}>{s === "doing" ? "排队" : s === "bad" ? "退回" : "自定义词"}</StatusWord>
            </div>
          ))}
        </Card>

        <Card title="Avatar：20 / 28 × 首字母 / 中文 / 图片">
          {([28, 20] as const).map((size) => (
            <div className={styles.row} key={size}>
              <span className={styles.label}>{size}</span>
              <Avatar size={size} name="Zara" />
              <Avatar size={size} name="小满" />
              <Avatar size={size} name="" />
              <Avatar size={size} name="Zara" src={FACE} />
            </div>
          ))}
        </Card>
      </div>
    </div>
  );
}
