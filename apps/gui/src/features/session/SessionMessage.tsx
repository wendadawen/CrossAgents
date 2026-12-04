import { createContext, useContext, useEffect, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { Copy, Quote } from "lucide-react";
import type { RunDetail } from "@bindings/RunDetail";
import type { TranscriptTurn } from "@bindings/TranscriptTurn";
import { CopyButton } from "../../ui";
import { Prose } from "../../ui/Prose";
import { full as time } from "../../lib/time";
import { FOLD_INPUT, foldText, KICKOFF_SEPARATOR } from "../../lib/messageText";
import { typedByPerson } from "../../lib/conversation";
import { writeClipboard } from "../../lib/clipboard";
import { usePlatform } from "../../platform";
import { useLongPress } from "../../lib/useLongPress";
import { useSmoothText } from "../../lib/useSmoothText";
import { AdaptiveSheet } from "../../ui/AdaptiveSheet";
import { getVisualViewportBox } from "../../ui/floating";
import { MessageTimestamp } from "./MessageTimestamp";
import styles from "./SessionMessage.module.css";

/**
 * A person's own words, or a message recorded before senders were: a bubble. Their answer to a
 * question is drawn as the question and the answer instead (lib/conversation.ts).
 */
export const fromPerson = (turn: TranscriptTurn) => typedByPerson(turn.from);

/** Inserts selected assistant text as a markdown quote into the session composer. */
export const CiteContext = createContext<((text: string) => void) | undefined>(undefined);

export function PersonMessage({ children, sentAt }: { children: ReactNode; sentAt?: string }) {
  return (
    <div className={styles.personMessage}>
      <div className={styles.personMessageContent}>
        {children}
        {sentAt && <MessageTimestamp at={sentAt} kind="sent" />}
      </div>
    </div>
  );
}

/**
 * What a long press on a message opens on a touch screen: the copy and
 * quote a mouse finds by hovering, which a finger cannot.
 */
function MessageSheet({ title, text, onClose }: { title: string; text: string; onClose: () => void }) {
  const cite = useContext(CiteContext);
  const [failed, setFailed] = useState(false);
  return (
    <AdaptiveSheet open title={title} onClose={onClose} className="ca-row-sheet">
      <div className="ca-row-sheet-list" role="menu" aria-label={title}>
        <button
          type="button"
          role="menuitem"
          className="ca-row-menu-item"
          onClick={() =>
            void writeClipboard(text).then(onClose, () => setFailed(true))
          }
        >
          <Copy size={16} aria-hidden="true" />
          <span className="ca-row-menu-label">{failed ? "没能复制，再试一次" : "复制"}</span>
        </button>
        {cite && (
          <button
            type="button"
            role="menuitem"
            className="ca-row-menu-item"
            onClick={() => {
              onClose();
              cite(text);
            }}
          >
            <Quote size={16} aria-hidden="true" />
            <span className="ca-row-menu-label">引用到输入框</span>
          </button>
        )}
      </div>
    </AdaptiveSheet>
  );
}

/** A long press on a touch screen opens the message's sheet; nothing changes for a mouse. */
function useMessageSheet(title: string, text: string) {
  const touch = usePlatform().input === "touch";
  const [open, setOpen] = useState(false);
  const press = useLongPress(() => setOpen(true), touch);
  const sheet = open ? <MessageSheet title={title} text={text} onClose={() => setOpen(false)} /> : null;
  return { press, sheet };
}

export function Bubble({ turn, tree }: { turn: TranscriptTurn; tree: RunDetail[] }) {
  const [open, setOpen] = useState(false);
  // Still the raw input: the fold below is what gets cut, never this.
  const request = tree.find(({ run }) => turn.input.startsWith(run.request.trim() + KICKOFF_SEPARATOR))?.run.request.trim();
  const visible = request === undefined || open ? turn.input : request;
  const long = request === undefined && turn.input.length > FOLD_INPUT;
  // Cut before parsing, so a fold in the middle of a fence or a link stays text (lib/messageText).
  const shown = long && !open ? foldText(turn.input) : visible;
  const { press, sheet } = useMessageSheet("这条消息", turn.input);
  return (
    <div className={`bubble ${styles.bubbleMd}`} title={time(turn.sent_at)} {...press}>
      {sheet}
      <div className="bubble-text">
        <Prose text={shown} />
      </div>
      <div className="bubble-foot">
        {request !== undefined && (
          <button type="button" className="tools-more" aria-expanded={open} onClick={() => setOpen(!open)}>
            {open ? "收起上下文 ▾" : "已附上下文（成员、校验、会话）▸"}
          </button>
        )}
        {long && (
          <button type="button" className="tools-more" onClick={() => setOpen(!open)}>
            {open ? "收起" : `展开全部（${turn.input.length} 字）`}
          </button>
        )}
        <CopyButton className="msg-copy" text={turn.input} iconOnly title="复制这条消息的 markdown 原文" />
      </div>
    </div>
  );
}

/** One stretch of the agent's reply, finished or still streaming (`text` is the whole of it so far). */
export function AgentText({ text, streaming = false, completedAt }: {
  text: string;
  streaming?: boolean;
  completedAt?: string;
}) {
  const cite = useContext(CiteContext);
  const boxRef = useRef<HTMLDivElement>(null);
  const [pop, setPop] = useState<{ x: number; y: number; text: string } | null>(null);
  const displayText = useSmoothText(text, streaming);

  useEffect(() => {
    if (!pop) return;
    const hide = () => setPop(null);
    window.addEventListener("scroll", hide, true);
    window.addEventListener("pointerdown", hide);
    return () => {
      window.removeEventListener("scroll", hide, true);
      window.removeEventListener("pointerdown", hide);
    };
  }, [pop]);

  const onMouseUp = () => {
    if (!cite || !boxRef.current) return;
    const sel = window.getSelection();
    if (!sel || sel.isCollapsed || !sel.rangeCount) {
      setPop(null);
      return;
    }
    const picked = sel.toString().trim();
    if (!picked) {
      setPop(null);
      return;
    }
    const range = sel.getRangeAt(0);
    if (!boxRef.current.contains(range.commonAncestorContainer)) {
      setPop(null);
      return;
    }
    const rect = range.getBoundingClientRect();
    if (rect.width === 0 && rect.height === 0) return;
    const vv = getVisualViewportBox();
    const xMargin = 26;
    const x = Math.max(vv.offsetLeft + xMargin, Math.min(vv.offsetLeft + vv.width - xMargin, rect.left + rect.width / 2));
    const y = Math.max(vv.offsetTop + 40, Math.min(vv.offsetTop + vv.height - 8, rect.top - 8));
    setPop({ x, y, text: picked });
  };

  const popStyle: CSSProperties | undefined = pop ? { left: pop.x, top: pop.y } : undefined;
  const { press, sheet } = useMessageSheet("这段回复", text);
  return (
    <div className="agent-text" ref={boxRef} onMouseUp={onMouseUp} {...press}>
      {sheet}
      <Prose text={displayText} />
      <div className={`copy-row${completedAt ? ` ${styles.completedReply}` : ""}`}>
        {completedAt && <MessageTimestamp at={completedAt} kind="completed" />}
        {cite && (
          <button
            type="button"
            className="msg-copy msg-cite"
            title="引用这段回复到输入框"
            aria-label="引用这段回复到输入框"
            onClick={() => cite(text)}
          >
            <Quote size={12} aria-hidden="true" />
          </button>
        )}
        <CopyButton className="msg-copy" text={text} iconOnly title="复制这段回复的 markdown 原文" />
      </div>
      {pop &&
        cite &&
        createPortal(
          <button
            type="button"
            className={styles.citePop}
            style={popStyle}
            title="引用到输入框"
            aria-label="引用到输入框"
            onPointerDown={(e) => {
              e.preventDefault();
              e.stopPropagation();
              cite(pop.text);
              window.getSelection()?.removeAllRanges();
              setPop(null);
            }}
          >
            <Quote size={13} aria-hidden="true" />
          </button>,
          document.body,
        )}
    </div>
  );
}
