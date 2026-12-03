import type { ReactNode } from "react";
import { CODE_STEPS, countdown } from "../lib/link";
import type { PairingCodeState } from "../lib/usePairingCode";
import { ErrorBox } from "./Badges";
import { InfoTip } from "./InfoTip";

type ModalClasses = Record<string, string>;

/** Shared pairing-code input, live expiration preview, step progress, error guidance, and submit bar. */
export function PairingCodeForm({
  state,
  variant,
  autoFocus,
  canScanQr = false,
  beforeInput,
  onCancel,
  modalClasses,
}: {
  state: PairingCodeState;
  variant: "panel" | "modal";
  autoFocus?: boolean;
  canScanQr?: boolean;
  beforeInput?: ReactNode;
  onCancel?: () => void;
  modalClasses?: ModalClasses;
}) {
  const { code, setCode, busy, stepIndex, failure, now, preview, onSubmit } = state;

  if (variant === "modal" && modalClasses) {
    const s = modalClasses;
    return (
      <form className={s.form} onSubmit={onSubmit}>
        <label className={s.field}>
          <span className={s.label}>配对码</span>
          <textarea
            data-field="code"
            className={s.codeInput}
            value={code}
            onChange={(e) => setCode(e.target.value)}
            placeholder="ca1-…"
            rows={3}
            spellCheck={false}
            autoComplete="off"
            autoFocus={autoFocus}
            disabled={busy}
          />
        </label>

        {preview && (
          <div className={`${s.preview} ${preview.ok ? s.previewOk : s.previewBad}`} role="status" data-role="code-preview">
            {preview.ok
              ? `${preview.host} · ${countdown(preview.expires, now)} 后过期 · ${preview.relay ? "中继可用" : "仅局域网"}`
              : preview.error}
          </div>
        )}

        {busy && (
          <div className={s.steps} role="status">
            <div className={s.stepLead}>
              {stepIndex >= 0 ? `第 ${stepIndex + 1}/${CODE_STEPS.length} 步：${CODE_STEPS[stepIndex].label}` : "正在连接…"}
            </div>
            <ol className={s.stepList}>
              {CODE_STEPS.map((step, i) => (
                <li key={step.key} className={i < stepIndex ? s.stepDone : i === stepIndex ? s.stepNow : s.stepIdle}>
                  {step.label}
                </li>
              ))}
            </ol>
          </div>
        )}

        {failure && (
          <div className={s.errorBox} role="alert">
            <div className={s.errorTitle}>{failure.next.title}</div>
            <div className={s.errorMsg}>{failure.error}</div>
            <div className={s.errorHint}>{failure.next.next}</div>
          </div>
        )}

        <div className={s.actions}>
          {onCancel && (
            <button type="button" className={s.cancelBtn} onClick={onCancel} disabled={busy}>
              取消
            </button>
          )}
          <button type="submit" className={s.submitBtn} data-action="pair-code" disabled={busy || !preview?.ok}>
            {busy ? "连接中…" : "连接"}
          </button>
        </div>
      </form>
    );
  }

  return (
    <form className="form conn-form" onSubmit={onSubmit}>
      <ol className="guide-steps">
        <li>
          <div className="guide-step-title">
            在目标 Hub 生成配对码
            <InfoTip text="在目标 Hub 打开「设置 → 我的Hub」里的「共享 Hub」生成。没有界面时，在那台机器上运行 crossagents link on && crossagents link invite。" />
          </div>
        </li>
        <li>
          <div className="guide-step-title">{canScanQr ? "粘贴或扫码填入配对码" : "粘贴配对码"}</div>
          {beforeInput}
          <textarea
            data-field="code"
            className="mono code-input"
            value={code}
            onChange={(e) => setCode(e.target.value)}
            placeholder="ca1-…"
            rows={3}
            spellCheck={false}
            autoComplete="off"
            disabled={busy}
            aria-label="配对码"
          />
          {preview && (
            <div className={`setting-hint code-preview ${preview.ok ? "ok" : "bad"}`} role="status" data-role="code-preview">
              {preview.ok
                ? `Hub：${preview.host} · 还剩 ${countdown(preview.expires, now)} 过期 · ${preview.relay ? "经中继可外网连接" : "无中继：仅限局域网"}${preview.lan ? ` · ${preview.lan} 个局域网地址` : ""}`
                : preview.error}
            </div>
          )}
        </li>
      </ol>
      {busy && (
        <div className="conn-steps" role="status">
          <div>{stepIndex >= 0 ? `第 ${stepIndex + 1} 步，共 ${CODE_STEPS.length} 步：${CODE_STEPS[stepIndex].label}` : "正在开始…"}</div>
          <ol>
            {CODE_STEPS.map((step, i) => (
              <li key={step.key} className={i < stepIndex ? "done" : i === stepIndex ? "now" : ""}>
                {step.label}
              </li>
            ))}
          </ol>
        </div>
      )}
      {failure && (
        <>
          <ErrorBox error={failure.error} />
          <div className="notice">
            <strong>{failure.next.title}</strong>
            <div className="setting-hint">{failure.next.next}</div>
          </div>
        </>
      )}
      <div className="row">
        <button className="primary" type="submit" data-action="pair-code" disabled={busy || !preview?.ok}>
          {busy ? "连接中…" : "连接"}
        </button>
        {busy && <span className="setting-hint">首次连接可能需要几秒…</span>}
      </div>
    </form>
  );
}
