// Files with a message: the files a sent message carried (images as thumbnails, media as cards).

import { useEffect, useState } from "react";
import type { Attachment } from "@bindings/Attachment";
import { Icon } from ".";
import { ImageThumb } from "./Prose";
import { MediaCard } from "./MediaCard";
import { bytes, isImage, kindOf, mimeOf } from "../lib/attachments";
import { loadAttachmentImage } from "../lib/mediaLoader";
import type { Held } from "../lib/useHeld";
import rw from "./RunWidgets.module.css";

export { ImageThumb };
export type { Held };

/** The files waiting in the composer, each with a remove button. */
export function HeldFiles({ files, onRemove }: { files: Held[]; onRemove: (key: number) => void }) {
  if (!files.length) return null;
  return (
    <div className={rw.heldFiles}>
      {files.map((f) => (
        <span key={f.key} className={`file-chip ${rw.fileChip}`} title={`${f.name} · ${f.mime} · ${bytes(f.size)}`}>
          {f.preview ? <img src={f.preview} alt="" /> : <span className={rw.fileExt}>{ext(f.name)}</span>}
          <span className={rw.fileName}>{f.name}</span>
          <button className="ghost icon" onClick={() => onRemove(f.key)} aria-label={`去掉 ${f.name}`}>
            <Icon name="close" size={12} />
          </button>
        </span>
      ))}
    </div>
  );
}

/** Files a sent message carried: images as thumbnails, audio/video/PDF/text as inline playable/previewable cards. */
export function TurnFiles({ agent, files }: { agent: string; files: Attachment[] }) {
  if (!files.length) return null;
  return (
    <div className={rw.turnFilesList}>
      {files.map((f) => {
        if (isImage(f.mime)) return <Thumb key={f.id + f.name} agent={agent} file={f} />;
        const k = kindOf(f.mime) ?? kindOf(mimeOf(f.name, f.mime)) ?? "file";
        if (k === "image") return <Thumb key={f.id + f.name} agent={agent} file={f} />;
        return (
          <MediaCard
            key={f.id + f.name}
            source={{ kind: "attachment", agent, id: f.id, mime: f.mime }}
            mediaKind={k}
            label={f.name}
            sizeHint={f.size}
          />
        );
      })}
    </div>
  );
}

/** Files a queued message carries, small enough for a queue row: a thumbnail, or its kind. */
export function MiniFiles({ agent, files }: { agent: string; files: Attachment[] }) {
  if (!files.length) return null;
  return (
    <span className={rw.miniFiles}>
      {files.map((f) => (isImage(f.mime) ? <Thumb key={f.id + f.name} agent={agent} file={f} /> : <FileCard key={f.id + f.name} file={f} />))}
    </span>
  );
}

function FileCard({ file }: { file: Attachment }) {
  return (
    <span className={`file-chip ${rw.fileChip}`} title={`${file.path}`}>
      <span className={rw.fileExt}>{ext(file.name)}</span>
      <span className={rw.fileName}>{file.name}</span>
      <span className={`muted ${rw.tiny}`}>{bytes(file.size)}</span>
    </span>
  );
}

function Thumb({ agent, file }: { agent: string; file: Attachment }) {
  const [src, setSrc] = useState<string>();
  useEffect(() => {
    let live = true;
    loadAttachmentImage(agent, file.id).then(
      (c) => live && setSrc(`data:${c.mime};base64,${c.data}`),
      () => {},
    );
    return () => {
      live = false;
    };
  }, [agent, file.id]);
  if (!src) return <FileCard file={file} />;
  return <ImageThumb src={src} alt={file.name} title={`${file.name} ? ${bytes(file.size)}`} />;
}

function ext(name: string): string {
  const e = name.split(".").pop() ?? "";
  return e && e !== name ? e.slice(0, 4).toUpperCase() : "FILE";
}
