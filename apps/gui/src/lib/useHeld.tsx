import { useRef, useState, type ClipboardEvent, type DragEvent } from "react";
import type { AttachmentSupport } from "@bindings/AttachmentSupport";
import type { AttachmentUpload } from "@bindings/AttachmentUpload";
import { Icon } from "../ui";
import { acceptFor, isImage, mimeOf, refusal, supportNote } from "./attachments";
import { IMAGE_SEND_BYTES, shrinkPlan, shrunkName } from "./imageShrink";

/** A file in the composer: what goes to the hub, and a preview for images. */
export type Held = AttachmentUpload & { key: number; size: number; preview?: string };

let nextKey = 0;

function read(file: File): Promise<Held> {
  return new Promise((done, fail) => {
    const reader = new FileReader();
    reader.onerror = () => fail(reader.error ?? new Error(`cannot read ${file.name}`));
    reader.onload = () => {
      const url = String(reader.result);
      const mime = mimeOf(file.name, file.type);
      done({ key: ++nextKey, name: file.name || "粘贴的图片.png", mime, size: file.size, data: url.slice(url.indexOf(",") + 1), preview: isImage(mime) ? url : undefined });
    };
    reader.readAsDataURL(file);
  });
}

function encode(canvas: HTMLCanvasElement, mime: string, quality?: number): Promise<Blob | null> {
  return new Promise((done) => canvas.toBlob(done, mime, quality));
}

/**
 * A picture too big for the models (shrinkPlan says when), drawn again smaller: PNG stays
 * PNG when that is small enough, else JPEG, at lower quality and size until it fits. Any
 * failure leaves the file as it was, for the usual limits to judge.
 */
async function shrink(file: File): Promise<File> {
  const mime = mimeOf(file.name, file.type);
  if (!/^image\/(png|jpeg|webp)$/.test(mime)) return file;
  let bitmap: ImageBitmap | undefined;
  try {
    bitmap = await createImageBitmap(file);
    let plan = shrinkPlan(mime, file.size, bitmap.width, bitmap.height);
    if (!plan) return file;
    const canvas = document.createElement("canvas");
    for (let pass = 0; pass < 4; pass++) {
      canvas.width = plan.width;
      canvas.height = plan.height;
      const ctx = canvas.getContext("2d");
      if (!ctx) return file;
      ctx.fillStyle = "white";
      if (mime !== "image/png") ctx.fillRect(0, 0, plan.width, plan.height);
      ctx.drawImage(bitmap, 0, 0, plan.width, plan.height);
      if (mime === "image/png") {
        const png = await encode(canvas, "image/png");
        if (png && png.size <= IMAGE_SEND_BYTES) return new File([png], shrunkName(file.name, "image/png"), { type: "image/png" });
        ctx.globalCompositeOperation = "destination-over";
        ctx.fillRect(0, 0, plan.width, plan.height);
        ctx.globalCompositeOperation = "source-over";
      }
      for (const quality of [0.9, 0.8, 0.7]) {
        const jpeg = await encode(canvas, "image/jpeg", quality);
        if (jpeg && jpeg.size <= IMAGE_SEND_BYTES) return new File([jpeg], shrunkName(file.name, "image/jpeg"), { type: "image/jpeg" });
      }
      plan = { width: Math.max(1, Math.round(plan.width * 0.75)), height: Math.max(1, Math.round(plan.height * 0.75)) };
    }
    return file;
  } catch {
    return file;
  } finally {
    bitmap?.close();
  }
}

/** The composer's files: add (checked against the hub's limits and the agent's kinds), remove, clear. */
export function useHeld(onError: (why: string | undefined) => void, support?: AttachmentSupport | null, driver?: string | null) {
  const [held, setHeld] = useState<Held[]>([]);
  const input = useRef<HTMLInputElement>(null);
  const canAttach = !support || support.image || support.pdf || support.text;
  const note = supportNote(support, driver);

  async function add(picked: File[]) {
    if (!picked.length) return;
    const files = await Promise.all(picked.map(shrink));
    const why = refusal(
      held,
      files.map((f) => ({ name: f.name, mime: mimeOf(f.name, f.type), size: f.size })),
      support,
      driver,
    );
    onError(why);
    if (why) return;
    try {
      const read_ = await Promise.all(files.map(read));
      setHeld((h) => [...h, ...read_]);
    } catch (err) {
      onError(err instanceof Error ? err.message : String(err));
    }
  }

  return {
    held,
    clear: () => setHeld([]),
    restore: (files: Held[]) => setHeld(files),
    remove: (key: number) => setHeld((h) => h.filter((f) => f.key !== key)),
    onPaste: (e: ClipboardEvent) => {
      const files = [...e.clipboardData.files];
      if (files.length) {
        e.preventDefault();
        void add(files);
      }
    },
    onDrop: (e: DragEvent) => {
      if (!e.dataTransfer.files.length) return;
      e.preventDefault();
      void add([...e.dataTransfer.files]);
    },
    onDragOver: (e: DragEvent) => {
      if (e.dataTransfer.types.includes("Files")) e.preventDefault();
    },
    /** The paperclip and its hidden file input. */
    picker: (
      <>
        <button
          type="button"
          className="ghost icon"
          onClick={() => input.current?.click()}
          disabled={!canAttach}
          title={canAttach ? (note ?? "添加附件（支持图片、音频、视频、PDF 和文本，可粘贴或拖入）") : (note ?? "当前不支持添加附件")}
          aria-label={canAttach ? (note ?? "添加附件") : (note ?? "当前不支持添加附件")}
        >
          <Icon name="attach" size={15} />
        </button>
        <input
          ref={input}
          type="file"
          multiple
          hidden
          accept={acceptFor(support)}
          onChange={(e) => {
            void add([...(e.target.files ?? [])]);
            e.target.value = "";
          }}
        />
      </>
    ),
  };
}
