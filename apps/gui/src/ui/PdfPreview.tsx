/// <reference types="vite/client" />

import { useEffect, useRef, useState } from "react";
import { Loader2 } from "lucide-react";
import type { PDFDocumentLoadingTask, PDFDocumentProxy, RenderTask } from "pdfjs-dist";
import pdfWorkerUrl from "pdfjs-dist/legacy/build/pdf.worker.min.mjs?url";
import { mediaErrorText } from "../lib/mediaLoader";
import styles from "./MediaCard.module.css";

// PDF.js reads the same Blob on every platform. Resource lookup is limited to assets bundled
// with the app; an untrusted document cannot request arbitrary paths through a font or CMap name.
const cmapAssets = import.meta.glob<string>("../../node_modules/pdfjs-dist/cmaps/*.bcmap", { eager: true, query: "?url&no-inline", import: "default" });
const fontAssets = import.meta.glob<string>("../../node_modules/pdfjs-dist/standard_fonts/*.{pfb,ttf}", { eager: true, query: "?url&no-inline", import: "default" });

async function pdfAsset(assets: Record<string, string>, path: string): Promise<Uint8Array> {
  const url = assets[path];
  if (!url) throw new Error("PDF 资源不存在");
  const res = await fetch(url);
  if (!res.ok) throw new Error("PDF 资源加载失败");
  return new Uint8Array(await res.arrayBuffer());
}

class PdfCMapFactory {
  async fetch({ name }: { name: string }) {
    return { cMapData: await pdfAsset(cmapAssets, `../../node_modules/pdfjs-dist/cmaps/${name}.bcmap`), isCompressed: true };
  }
}

class PdfFontFactory {
  async fetch({ filename }: { filename: string }) {
    return pdfAsset(fontAssets, `../../node_modules/pdfjs-dist/standard_fonts/${filename}`);
  }
}

export function PdfPreview({ blob }: { blob: Blob }) {
  const [pdf, setPdf] = useState<PDFDocumentProxy>();
  const [page, setPage] = useState(1);
  const [zoom, setZoom] = useState(1);
  const [width, setWidth] = useState(0);
  const [busy, setBusy] = useState(true);
  const [error, setError] = useState<string>();
  const viewport = useRef<HTMLDivElement>(null);
  const surface = useRef<HTMLDivElement>(null);

  useEffect(() => {
    let live = true;
    let task: PDFDocumentLoadingTask | undefined;
    setPdf(undefined);
    setBusy(true);
    setError(undefined);
    void (async () => {
      const [pdfjs, data] = await Promise.all([import("pdfjs-dist/legacy/build/pdf.mjs"), blob.arrayBuffer()]);
      if (!live) return;
      pdfjs.GlobalWorkerOptions.workerSrc = pdfWorkerUrl;
      task = pdfjs.getDocument({
        data: new Uint8Array(data),
        isEvalSupported: false,
        useWorkerFetch: false,
        CMapReaderFactory: PdfCMapFactory,
        StandardFontDataFactory: PdfFontFactory,
        stopAtErrors: true,
      });
      const doc = await task.promise;
      if (live) setPdf(doc);
    })().catch((err) => {
      if (!live) return;
      setError(mediaErrorText(err));
      setBusy(false);
    });
    return () => {
      live = false;
      void task?.destroy().catch(() => {});
    };
  }, [blob]);

  useEffect(() => {
    const el = viewport.current;
    if (!el) return;
    const update = () => {
      const css = getComputedStyle(el);
      const horizontalPadding = parseFloat(css.paddingLeft) + parseFloat(css.paddingRight);
      setWidth(Math.max(0, el.clientWidth - horizontalPadding));
    };
    const observer = new ResizeObserver(update);
    observer.observe(el);
    update();
    return () => observer.disconnect();
  }, []);

  useEffect(() => {
    if (!pdf || !width || !surface.current) return;
    const target = surface.current;
    let live = true;
    let task: RenderTask | undefined;
    setBusy(true);
    setError(undefined);
    target.replaceChildren();
    if (viewport.current) viewport.current.scrollTop = 0;
    void (async () => {
      const pdfPage = await pdf.getPage(page);
      if (!live) return;
      const natural = pdfPage.getViewport({ scale: 1 });
      const cssScale = width / natural.width * zoom;
      const pixelScale = Math.min(
        cssScale * Math.min(window.devicePixelRatio || 1, 2),
        4096 / Math.max(natural.width, natural.height),
        Math.sqrt(8_000_000 / (natural.width * natural.height)),
      );
      const scaled = pdfPage.getViewport({ scale: pixelScale });
      const canvas = document.createElement("canvas");
      canvas.width = Math.ceil(scaled.width);
      canvas.height = Math.ceil(scaled.height);
      canvas.style.width = `${natural.width * cssScale}px`;
      canvas.style.height = `${natural.height * cssScale}px`;
      canvas.setAttribute("aria-label", `PDF 第 ${page} 页`);
      const canvasContext = canvas.getContext("2d");
      if (!canvasContext) throw new Error("无法创建 PDF 画布");
      task = pdfPage.render({ canvasContext, viewport: scaled });
      await task.promise;
      pdfPage.cleanup();
      if (!live) return;
      target.replaceChildren(canvas);
      setBusy(false);
    })().catch((err) => {
      if (!live) return;
      setError(mediaErrorText(err));
      setBusy(false);
    });
    return () => {
      live = false;
      task?.cancel();
      target.replaceChildren();
    };
  }, [pdf, page, width, zoom]);

  return <>
    <div ref={viewport} className={styles.mediaPdfViewport}>
      {busy && <div className={styles.mediaPdfMessage} role="status"><Loader2 size={16} className="spin" />{pdf ? "正在渲染…" : "正在打开 PDF…"}</div>}
      {error && <div className={`${styles.mediaPdfMessage} ${styles.mediaError}`} role="alert">{error}</div>}
      <div ref={surface} className={styles.mediaPdfPage} />
    </div>
    {pdf && <div className={styles.mediaPdfControls}>
      <button type="button" className="ghost small" disabled={page <= 1} onClick={() => setPage(page - 1)}>上一页</button>
      <span>{page} / {pdf.numPages}</span>
      <button type="button" className="ghost small" disabled={page >= pdf.numPages} onClick={() => setPage(page + 1)}>下一页</button>
      <button type="button" className="ghost small" aria-label="缩小 PDF" disabled={zoom <= 1} onClick={() => setZoom(zoom - 0.5)}>−</button>
      <button type="button" className="ghost small" aria-label="放大 PDF" disabled={zoom >= 2} onClick={() => setZoom(zoom + 0.5)}>+</button>
    </div>}
  </>;
}
