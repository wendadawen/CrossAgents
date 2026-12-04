import { useRef, useState, type ChangeEvent } from "react";
import { errorText } from "../../api";
import { exportPreferences, importPreferences, PREFERENCES_MAX_BYTES } from "../../lib/preferencesTransfer";
import { FONT_SIZES, MODES, setTheme, useTheme } from "../../lib/theme";
import { ErrorBox } from "../../ui";
import { SettingRow } from "../../ui/SettingRow";
import { AboutPage } from "./AboutPage";

/** Consolidated `偏好与关于` settings page: theme/appearance, preference transfer, and version/updates. */
export function PreferencesPage() {
  const theme = useTheme();
  return (
    <>
      <section className="settings-section">
        <div className="settings-head">
          <h2>外观与偏好</h2>
        </div>
        <div className="setting-card">
          <SettingRow
            label="主题"
            descriptionTip="跟随系统时自动切换深浅色。"
            control={
              <div className="segmented" role="radiogroup" aria-label="主题">
                {MODES.map((m) => (
                  <button
                    key={m.key}
                    type="button"
                    role="radio"
                    aria-checked={theme.mode === m.key}
                    className={theme.mode === m.key ? "active" : ""}
                    onClick={() => setTheme({ mode: m.key })}
                  >
                    {m.label}
                  </button>
                ))}
              </div>
            }
          />
          <SettingRow
            label="字体大小"
            descriptionTip="全局缩放界面与对话文字大小。"
            control={
              <div className="segmented" role="radiogroup" aria-label="字体大小" title="全局缩放界面与对话文字大小">
                {FONT_SIZES.map((f) => (
                  <button
                    key={f.key}
                    type="button"
                    role="radio"
                    aria-checked={theme.fontSize === f.key}
                    className={theme.fontSize === f.key ? "active" : ""}
                    onClick={() => setTheme({ fontSize: f.key })}
                  >
                    {f.label}
                  </button>
                ))}
              </div>
            }
          />
        </div>
        <PreferencesTransfer />
      </section>
      <section className="settings-section">
        <div className="settings-head">
          <h2>关于与更新</h2>
        </div>
        <AboutPage />
      </section>
    </>
  );
}

function PreferencesTransfer() {
  const picker = useRef<HTMLInputElement>(null);
  const [error, setError] = useState<string>();

  function download() {
    try {
      const url = URL.createObjectURL(new Blob([exportPreferences(localStorage)], { type: "application/json" }));
      const link = document.createElement("a");
      link.href = url;
      link.download = "CrossAgents-个性化设置.json";
      link.click();
      setTimeout(() => URL.revokeObjectURL(url), 1000);
      setError(undefined);
    } catch {
      setError("无法导出这台设备的设置。");
    }
  }

  async function upload(event: ChangeEvent<HTMLInputElement>) {
    const file = event.target.files?.[0];
    event.target.value = "";
    if (!file) return;
    try {
      if (file.size > PREFERENCES_MAX_BYTES) throw new Error("设置文件超过 2 MiB");
      importPreferences(await file.text(), localStorage);
      location.reload();
    } catch (err) {
      setError(`导入失败。${errorText(err)}`);
    }
  }

  return (
    <div className="setting-card">
      <SettingRow
        label="迁移个性化设置"
        descriptionTip="导出或导入本机主题、资料和布局。"
        control={<>
          <button type="button" onClick={download}>导出设置</button>
          <button type="button" onClick={() => picker.current?.click()}>导入设置</button>
          <input ref={picker} type="file" accept=".json,application/json" hidden onChange={upload} />
        </>}
      />
      <ErrorBox error={error} />
    </div>
  );
}
