import { useEffect, useRef, useState } from "react";
import jsQR from "jsqr";
import { X } from "lucide-react";
import { useBackHandler } from "../lib/useBackHandler";
import { useEscapeKey } from "../lib/useEscapeKey";
import styles from "./PairingGate.module.css";

export function QrScannerModal({
  onScanned,
  onClose,
}: {
  onScanned: (code: string) => void;
  onClose: () => void;
}) {
  const videoRef = useRef<HTMLVideoElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const [hint, setHint] = useState("将电脑端 CrossAgents 的配对二维码置于框内");
  const [error, setError] = useState<string>();

  useBackHandler(true, onClose);
  useEscapeKey(true, onClose);

  useEffect(() => {
    let active = true;
    let stream: MediaStream | null = null;
    let rafId = 0;

    async function start() {
      if (!navigator.mediaDevices?.getUserMedia) {
        setError("当前浏览器不支持相机扫码（请确认在 HTTPS 页面下打开），或返回手动粘贴配对码。");
        return;
      }
      try {
        stream = await navigator.mediaDevices.getUserMedia({
          video: { facingMode: { ideal: "environment" } },
          audio: false,
        });
        if (!active) {
          stream.getTracks().forEach((t) => t.stop());
          return;
        }
        const video = videoRef.current;
        if (!video) return;
        video.srcObject = stream;
        await video.play();
        tick();
      } catch (err) {
        setError(
          `无法打开相机：${err instanceof Error ? err.message : String(err)}。你也可以返回直接粘贴 ca1-... 配对码。`,
        );
      }
    }

    function tick() {
      if (!active) return;
      const video = videoRef.current;
      const canvas = canvasRef.current;
      if (video && canvas && video.readyState === video.HAVE_ENOUGH_DATA && video.videoWidth > 0) {
        const w = Math.min(video.videoWidth, 640);
        const h = Math.round((video.videoHeight / video.videoWidth) * w);
        canvas.width = w;
        canvas.height = h;
        const ctx = canvas.getContext("2d", { willReadFrequently: true });
        if (ctx) {
          ctx.drawImage(video, 0, 0, w, h);
          const imgData = ctx.getImageData(0, 0, w, h);
          const found = jsQR(imgData.data, imgData.width, imgData.height, {
            inversionAttempts: "dontInvert",
          });
          if (found?.data) {
            const text = found.data.trim();
            if (text.startsWith("ca1-")) {
              active = false;
              navigator.vibrate?.(30);
              onScanned(text);
              return;
            }
            setHint("扫到的不是 CrossAgents 配对码（应以 ca1- 开头）");
          }
        }
      }
      rafId = requestAnimationFrame(tick);
    }

    void start();
    return () => {
      active = false;
      cancelAnimationFrame(rafId);
      stream?.getTracks().forEach((t) => t.stop());
    };
  }, [onScanned]);

  return (
    <div className={styles.qrFullscreen} role="dialog" aria-modal="true" aria-label="扫码配对">
      <div className={styles.qrTopbar}>
        <button type="button" className={styles.qrCloseBtn} onClick={onClose} aria-label="关闭扫码">
          <X size={20} />
        </button>
        <h1 className={styles.qrTitle}>扫码配对</h1>
      </div>

      <div className={styles.qrVideoWrap}>
        {error ? (
          <div className={styles.qrErrorBox}>
            <h3>无法调用相机</h3>
            <p>{error}</p>
            <button type="button" className="primary" onClick={onClose}>
              返回粘贴配对码
            </button>
          </div>
        ) : (
          <>
            <video ref={videoRef} playsInline muted />
            <canvas ref={canvasRef} className={styles.hiddenCanvas} />
            <div className={styles.qrFrame} />
            <div className={styles.qrHintWrap}>
              <span className={styles.qrHintPill}>{hint}</span>
            </div>
          </>
        )}
      </div>
    </div>
  );
}
