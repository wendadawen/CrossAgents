// Rich inline media & document cards for both agent replies (`![alt](path)` / `[label](audio.mp3)`)
// and user-sent attachments. Fetches bytes in chunks through the hub API and plays/previews from
// local Blob ObjectURLs so local desktop, remote desktop and web all work identically.

import { useCallback, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Download, Eye, FileAudio, FileText, FileVideo, Film, File as FileIcon, Loader2, Play, X } from "lucide-react";
import { CopyButton } from "./CopyControls";
import { PdfPreview } from "./PdfPreview";
import styles from "./MediaCard.module.css";
import { bytes, type Kind } from "../lib/attachments";
import { useOverlay, useOverlayViewport } from "./overlayStack";
import { downloadMedia } from "../platform/media";
import {
  attachmentCacheKey,
  getCachedMedia,
  loadAgentMedia,
  loadAttachmentBlob,
  mediaCacheKey,
  mediaErrorText,
  type LoadedMedia,
} from "../lib/mediaLoader";

type MediaSource =
  | { kind: "agentMedia"; agent: string; path: string }
  | { kind: "attachment"; agent: string; id: string; mime: string };

const fillWidth = (pct: number) => (el: HTMLSpanElement | null) => {
  if (el) el.style.width = `${pct}%`;
};

const AUTO_LOAD_AUDIO_BYTES = 8 * 1024 * 1024;
const AUTO_LOAD_VIDEO_BYTES = 3 * 1024 * 1024;

function extBadge(name: string, fallback: string): string {
  const clean = name.split(/[\\/]/).pop() ?? name;
  const dot = clean.lastIndexOf(".");
  if (dot > 0 && dot < clean.length - 1) return clean.slice(dot + 1).slice(0, 5).toUpperCase();
  return fallback.toUpperCase();
}

function fileNameOf(pathOrName: string): string {
  const clean = pathOrName.split(/[?#]/)[0] ?? pathOrName;
  return clean.split(/[\\/]/).pop() || clean;
}

type MediaCardProps = {
  source: MediaSource;
  mediaKind: Exclude<Kind, "image">;
  label: string;
  sizeHint?: number;
};

export function MediaCard(props: MediaCardProps) {
  const { source } = props;
  const cacheKey = source.kind === "agentMedia"
    ? mediaCacheKey(source.agent, source.path)
    : attachmentCacheKey(source.agent, source.id);
  return <MediaCardContent key={cacheKey} cacheKey={cacheKey} {...props} />;
}

function MediaCardContent({ source, mediaKind, label, sizeHint, cacheKey }: MediaCardProps & { cacheKey: string }) {
  const [loaded, setLoaded] = useState<LoadedMedia | undefined>(() => getCachedMedia(cacheKey));
  const [loading, setLoading] = useState(false);
  const [progress, setProgress] = useState<{ loaded: number; total: number } | undefined>();
  const [error, setError] = useState<string | undefined>();
  const [pdfOpen, setPdfOpen] = useState(false);
  const [saving, setSaving] = useState(false);
  const [saveStatus, setSaveStatus] = useState<string>();
  const [saveError, setSaveError] = useState<string>();
  const [textOpen, setTextOpen] = useState(false);

  const previewTrigger = useRef<HTMLButtonElement>(null);
  const previewRegion = useRef<HTMLDivElement>(null);
  const viewport = useOverlayViewport(pdfOpen && !!loaded);
  const previewLayer = useOverlay({ active: pdfOpen && !!loaded, region: previewRegion, modal: true, onClose: () => setPdfOpen(false), returnFocusRef: previewTrigger });

  const displayName = loaded?.name || fileNameOf(source.kind === "agentMedia" ? source.path : label);
  const titleText = label && label !== displayName ? label : displayName;
  const shownSize = loaded?.size ?? sizeHint;

  const fetchMedia = useCallback(async (): Promise<LoadedMedia | undefined> => {
    const cached = getCachedMedia(cacheKey);
    if (cached) {
      setError(undefined);
      setLoaded(cached);
      return cached;
    }
    setLoading(true);
    setError(undefined);
    setProgress(undefined);
    try {
      const onProgress = (got: number, total: number) => setProgress({ loaded: got, total });
      const res =
        source.kind === "agentMedia"
          ? await loadAgentMedia(source.agent, source.path, onProgress)
          : await loadAttachmentBlob(source.agent, source.id, label, source.mime, onProgress);
      setLoaded(res);
      return res;
    } catch (err) {
      setError(mediaErrorText(err));
      return undefined;
    } finally {
      setLoading(false);
    }
  }, [cacheKey, label, source]);

  // Auto-load audio (so TTS replies are immediately ready to play!) and small videos.
  useEffect(() => {
    if (loaded || loading || error) return;
    const shouldAuto =
      (mediaKind === "audio" && (sizeHint === undefined || sizeHint <= AUTO_LOAD_AUDIO_BYTES)) ||
      (mediaKind === "video" && sizeHint !== undefined && sizeHint <= AUTO_LOAD_VIDEO_BYTES);
    if (!shouldAuto) return;
    let live = true;
    void fetchMedia().then((res) => {
      if (!live) return;
      if (res) setLoaded(res);
    });
    return () => {
      live = false;
    };
  }, [cacheKey, error, fetchMedia, loaded, loading, mediaKind, sizeHint]);

  const handleDownload = async () => {
    if (saving || loading) return;
    setSaving(true);
    setSaveError(undefined);
    setSaveStatus(undefined);
    try {
      const res = loaded ?? (await fetchMedia());
      if (!res) return;
      const result = await downloadMedia(res.blob, res.name || displayName, (got, total) => {
        setSaveStatus(got === total ? "等待系统保存…" : `准备保存 ${Math.round(got / total * 100)}%`);
      });
      setSaveStatus(result === "saved" ? "已保存" : result === "cancelled" ? undefined : "已发起下载");
    } catch (err) {
      setSaveStatus(undefined);
      setSaveError(mediaErrorText(err));
    } finally {
      setSaving(false);
    }
  };

  const downloadStatus = saveError ? <div className={styles.mediaError} role="alert">{saveError}</div>
    : saveStatus ? <div className={styles.mediaStatus} role="status">{saveStatus}</div> : null;

  const handlePreviewPdf = async () => {
    const res = loaded ?? (await fetchMedia());
    if (res) setPdfOpen(true);
  };

  const handleToggleText = async () => {
    if (textOpen) {
      setTextOpen(false);
      return;
    }
    const res = loaded ?? (await fetchMedia());
    if (res) setTextOpen(true);
  };

  const pct =
    progress && progress.total > 0 ? Math.min(100, Math.round((progress.loaded / progress.total) * 100)) : undefined;

  if (mediaKind === "audio") {
    return (
      <div className={`${styles.mediaCard}`} title={source.kind === "agentMedia" ? source.path : displayName}>
        <div className={styles.mediaHead}>
          <span className={`${styles.mediaIcon} ${styles.audio}`}>
            <FileAudio size={15} />
          </span>
          <div className={styles.mediaMeta}>
            <span className={styles.mediaTitle}>{titleText}</span>
            <span className={styles.mediaSub}>
              {extBadge(displayName, "AUDIO")}
              {shownSize !== undefined ? ` · ${bytes(shownSize)}` : ""}
            </span>
          </div>
          <div className={styles.mediaActions}>
            {!loaded && !loading && (
              <button type="button" className="ghost small" onClick={() => void fetchMedia()}>
                <Play size={13} />
                <span>加载</span>
              </button>
            )}
            <button type="button" className="ghost icon" onClick={() => void handleDownload()} disabled={saving || loading} title="下载音频" aria-label="下载音频">
              <Download size={14} />
            </button>
          </div>
        </div>
        {loaded && (
          <audio className={styles.mediaAudioEl} controls preload="metadata" src={loaded.url}>
            您的环境不支持音频播放
          </audio>
        )}
        {loading && (
          <div className={styles.mediaStatus}>
            <Loader2 size={13} className="spin" />
            <span>加载音频中{pct !== undefined ? ` ${pct}%` : "…"}</span>
            {pct !== undefined && (
              <span className={styles.mediaBar}>
                <span ref={fillWidth(pct)} />
              </span>
            )}
          </div>
        )}
        {error && <div className={styles.mediaError} role="alert">{error}</div>}
        {downloadStatus}
      </div>
    );
  }

  if (mediaKind === "video") {
    return (
      <div className={`${styles.mediaCard}`} title={source.kind === "agentMedia" ? source.path : displayName}>
        <div className={styles.mediaHead}>
          <span className={`${styles.mediaIcon} ${styles.video}`}>
            <FileVideo size={15} />
          </span>
          <div className={styles.mediaMeta}>
            <span className={styles.mediaTitle}>{titleText}</span>
            <span className={styles.mediaSub}>
              {extBadge(displayName, "VIDEO")}
              {shownSize !== undefined ? ` · ${bytes(shownSize)}` : ""}
            </span>
          </div>
          <div className={styles.mediaActions}>
            {!loaded && !loading && (
              <button type="button" className="ghost small" onClick={() => void fetchMedia()}>
                <Film size={13} />
                <span>加载播放</span>
              </button>
            )}
            <button type="button" className="ghost icon" onClick={() => void handleDownload()} disabled={saving || loading} title="下载视频" aria-label="下载视频">
              <Download size={14} />
            </button>
          </div>
        </div>
        {loaded && (
          <video className={styles.mediaVideoEl} controls playsInline preload="metadata" src={loaded.url}>
            您的环境不支持视频播放
          </video>
        )}
        {loading && (
          <div className={styles.mediaStatus}>
            <Loader2 size={13} className="spin" />
            <span>加载视频中{pct !== undefined ? ` ${pct}%` : "…"}</span>
            {pct !== undefined && (
              <span className={styles.mediaBar}>
                <span ref={fillWidth(pct)} />
              </span>
            )}
          </div>
        )}
        {error && <div className={styles.mediaError} role="alert">{error}</div>}
        {downloadStatus}
      </div>
    );
  }

  if (mediaKind === "pdf") {
    return (
      <>
        <div className={`${styles.mediaCard}`} title={source.kind === "agentMedia" ? source.path : displayName}>
          <div className={styles.mediaHead}>
            <span className={`${styles.mediaIcon} ${styles.pdf}`}>PDF</span>
            <div className={styles.mediaMeta}>
              <span className={styles.mediaTitle}>{titleText}</span>
              <span className={styles.mediaSub}>
                PDF{shownSize !== undefined ? ` · ${bytes(shownSize)}` : ""}
              </span>
            </div>
            <div className={styles.mediaActions}>
              <button ref={previewTrigger} type="button" className="ghost small" onClick={() => void handlePreviewPdf()} disabled={loading}>
                {loading ? <Loader2 size={13} className="spin" /> : <Eye size={13} />}
                <span>预览</span>
              </button>
              <button type="button" className="ghost icon" onClick={() => void handleDownload()} disabled={saving || loading} title="下载 PDF" aria-label="下载 PDF">
                <Download size={14} />
              </button>
            </div>
          </div>
          {loading && (
            <div className={styles.mediaStatus} role="status">
              <span>加载中{pct !== undefined ? ` ${pct}%` : "…"}</span>
              {pct !== undefined && <span className={styles.mediaBar}><span ref={fillWidth(pct)} /></span>}
            </div>
          )}
          {error && <div className={styles.mediaError} role="alert">{error}</div>}
          {downloadStatus}
        </div>
        {pdfOpen && loaded && createPortal(
          <div
            ref={previewRegion}
            className={styles.mediaModal}
            style={{ top: viewport.offsetTop, left: viewport.offsetLeft, right: "auto", bottom: "auto", width: viewport.width, height: viewport.height }}
            role="dialog"
            aria-modal="true"
            aria-label={displayName}
            tabIndex={-1}
            onClick={() => { if (previewLayer.isTop()) setPdfOpen(false); }}
          >
            <div className={styles.mediaModalSheet} style={{ maxHeight: "100%" }} onClick={(e) => e.stopPropagation()}>
              <div className={styles.mediaModalBar}>
                <span className={styles.mediaModalTitle}>{displayName}</span>
                <div className={styles.mediaActions}>
                  <button type="button" className="ghost small" onClick={() => void handleDownload()} disabled={saving || loading}>
                    <Download size={13} />
                    <span>下载</span>
                  </button>
                  <button type="button" className="ghost icon" onClick={() => setPdfOpen(false)} aria-label="关闭预览">
                    <X size={16} />
                  </button>
                </div>
              </div>
              {downloadStatus && <div className={styles.mediaModalStatus}>{downloadStatus}</div>}
              <PdfPreview blob={loaded.blob} />
            </div>
          </div>, document.body,
        )}
      </>
    );
  }

  if (mediaKind === "text") {
    return (
      <div className={`${styles.mediaCard}`} title={source.kind === "agentMedia" ? source.path : displayName}>
        <div className={styles.mediaHead}>
          <span className={`${styles.mediaIcon} ${styles.text}`}>
            <FileText size={15} />
          </span>
          <div className={styles.mediaMeta}>
            <span className={styles.mediaTitle}>{titleText}</span>
            <span className={styles.mediaSub}>
              {extBadge(displayName, "TXT")}
              {shownSize !== undefined ? ` · ${bytes(shownSize)}` : ""}
            </span>
          </div>
          <div className={styles.mediaActions}>
            <button type="button" className="ghost small" onClick={() => void handleToggleText()} disabled={loading}>
              {loading ? <Loader2 size={13} className="spin" /> : <Eye size={13} />}
              <span>{textOpen ? "收起" : "预览"}</span>
            </button>
            <button type="button" className="ghost icon" onClick={() => void handleDownload()} disabled={saving || loading} title="下载文件" aria-label="下载文件">
              <Download size={14} />
            </button>
          </div>
        </div>
        {loading && (
          <div className={styles.mediaStatus} role="status">加载中{pct !== undefined ? ` ${pct}%` : "…"}</div>
        )}
        {textOpen && loaded && (
          <div className={styles.mediaTextBody}>
            {loaded.text !== undefined ? (
              <>
                <div className={styles.mediaTextTools}>
                  <CopyButton text={loaded.text} iconOnly label="复制" title="复制文件内容" className="ghost small" />
                </div>
                <pre className={styles.mediaTextPre}>{loaded.text}</pre>
              </>
            ) : (
              <div className={styles.mediaStatus}>文件较大或非 UTF-8 文本，请点击下载查看</div>
            )}
          </div>
        )}
        {error && <div className={styles.mediaError} role="alert">{error}</div>}
        {downloadStatus}
      </div>
    );
  }

  // Generic binary/document file (zip, docx, xlsx, pptx, epub, ...)
  return (
    <div className={`${styles.mediaCard}`} title={source.kind === "agentMedia" ? source.path : displayName}>
      <div className={styles.mediaHead}>
        <span className={`${styles.mediaIcon} ${styles.file}`}>
          <FileIcon size={15} />
        </span>
        <div className={styles.mediaMeta}>
          <span className={styles.mediaTitle}>{titleText}</span>
          <span className={styles.mediaSub}>
            {extBadge(displayName, "FILE")}
            {shownSize !== undefined ? ` · ${bytes(shownSize)}` : ""}
          </span>
        </div>
        <div className={styles.mediaActions}>
          <button type="button" className="ghost small" onClick={() => void handleDownload()} disabled={saving || loading}>
            {loading ? <Loader2 size={13} className="spin" /> : <Download size={13} />}
            <span>下载</span>
          </button>
        </div>
      </div>
      {loading && (
        <div className={styles.mediaStatus} role="status">
          <span>加载中{pct !== undefined ? ` ${pct}%` : "…"}</span>
          {pct !== undefined && <span className={styles.mediaBar}><span ref={fillWidth(pct)} /></span>}
        </div>
      )}
      {error && <div className={styles.mediaError} role="alert">{error}</div>}
      {downloadStatus}
    </div>
  );
}
