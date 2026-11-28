// 设置 → 连接 (docs/MULTI-NODE.md §4.3, §14): which hub this window talks to, and guided ways
// to join two machines: this one is the centre (turn on the built-in hole punching and hand out
// a one-time pairing code), or this one joins a centre (paste the code). The
// token never reaches this page: pairing runs in the main process (`bridge.connection`), and a
// switch reloads the window.

import { lazy, Suspense, useEffect, useRef, useState, type FormEvent } from "react";
import type { DeviceLevel } from "@bindings/DeviceLevel";
import type { LinkInvite } from "@bindings/LinkInvite";
import type { LinkStatus } from "@bindings/LinkStatus";
import type { ConnectionState, CrossAgentsBridge, PairStep, RemoteClientBridge, RemoteRelayDiagItem } from "../bridge";
import { ApiError, api, errorText } from "../api";
import { CopyButton, ErrorBox, Field, InfoTip, SettingLabel } from "../components";
import { useHubInfo } from "../hub";
import { connectionWords, targetWords } from "../lib/connection";
import { CODE_STEPS, codeFailure, codeStepIndex, countdown, entranceWords, linkDetails, pathWords, previewCode, type CodeFailure } from "../lib/link";
import { useConnectionState } from "../lib/useConnection";
import { useFeatureSupport } from "../lib/features";
import { useRemoteSnapshot } from "../lib/useRemoteSnapshot";
import { useArmed } from "../parts";
import { when } from "../lib/time";
import { PairingQr } from "../PairingQr";
import { ExternalMcpSection } from "./Agents";

type Bridge = NonNullable<CrossAgentsBridge["connection"]>;

const LazyQrScannerModal = lazy(() =>
  import("../remote/QrScannerModal").then((m) => ({ default: m.QrScannerModal })),
);

function relayHostLabel(url?: string | null): string {
  if (!url) return "";
  try {
    return new URL(url).host;
  } catch {
    return url;
  }
}

export function ConnectionPage() {
  const bridge = window.crossagents?.connection;
  const state = useConnectionState();
  // A plain browser tab has no main process: no token storage, so no remote hub.
  if (!bridge) {
    return (
      <>
        <section className="settings-section">
          <p className="settings-lead">
            浏览器仅支持连接当前中心；配对远程中心请使用桌面端或手机 App。
          </p>
        </section>
        <ExternalMcpSection />
      </>
    );
  }
  if (!state) return <p className="settings-lead">正在读取连接状态…</p>;
  return <ConnectionForm bridge={bridge} state={state} />;
}

/** What the person came to do: join a centre, or let other machines join this one. */
type Goal = "join" | "host";

function ConnectionForm({ bridge, state }: { bridge: Bridge; state: ConnectionState }) {
  const remoteClient = window.crossagents?.remoteClient;
  const hubInfo = useHubInfo();
  const liveHost = state.mode === "remote" ? hubInfo.data?.machine?.hostname?.trim() : undefined;
  const effectiveState: ConnectionState =
    state.remote && liveHost && liveHost !== state.remote.target.host
      ? { ...state, remote: { ...state.remote, target: { ...state.remote.target, host: liveHost } } }
      : state;
  const paired = effectiveState.remote;
  // A machine with its own hub and nothing paired is most likely the centre.
  const canHost = !remoteClient && state.mode === "local" && state.bundledHub;
  const [goal, setGoal] = useState<Goal>(canHost && !paired ? "host" : "join");
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState<string>();
  const forget = useArmed();

  async function act(run: () => Promise<unknown>) {
    setBusy(true);
    setActionError(undefined);
    try {
      await run();
    } catch (err) {
      setActionError(errorText(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      <CurrentSection state={effectiveState} />

      {!remoteClient && (
        <section className="settings-section" data-section="guide">
          <div className="settings-head">
            <h2>要做什么</h2>
          </div>
          <div className="guide-goals" role="tablist" aria-label="要做什么">
            <button type="button" role="tab" aria-selected={goal === "join"} className={goal === "join" ? "active" : ""} data-action="goal-join" onClick={() => setGoal("join")}>
              <span className="guide-goal-title">
                连接主机
                <InfoTip focusable={false} text="连到另一台中心，并自动接入本机 CLI" />
              </span>
            </button>
            <button type="button" role="tab" aria-selected={goal === "host"} className={goal === "host" ? "active" : ""} data-action="goal-host" onClick={() => setGoal("host")}>
              <span className="guide-goal-title">
                共享本机
                <InfoTip focusable={false} text="将本机设为中心，生成配对码供其他设备连接" />
              </span>
            </button>
          </div>
        </section>
      )}

      {remoteClient || goal === "join" ? <JoinSection bridge={bridge} state={effectiveState} /> : <HostSection state={effectiveState} />}

      {paired && (
        <section className="settings-section">
          <div className="settings-head">
            <h2>已配对的中心</h2>
          </div>
          <div className="setting-card">
            <div className="setting-line">
              <div>
                <div className="setting-label">所在机器</div>
                <div className="setting-hint mono">
                  {targetWords(paired.target)}
                  {paired.via === "direct" ? " · HTTPS 直连" : " · 配对码（内置打洞）"}
                </div>
              </div>
            </div>
            {!remoteClient && (
              <>
                <div className="setting-line">
                  <SettingLabel
                    label="切回本机"
                    hint={state.bundledHub ? "切换回本机中心，将重新加载界面。" : "此安装包未附带中心，仅可连接远程中心。"}
                  />
                  <button disabled={busy || state.mode === "local" || !state.bundledHub} onClick={() => void act(() => bridge.use("local"))}>
                    切回本机
                  </button>
                </div>
                <div className="setting-line">
                  <SettingLabel
                    label={`连到 ${targetWords(paired.target)}`}
                    hint="切换回这台中心，将重新加载界面。"
                  />
                  <button disabled={busy || state.mode === "remote"} onClick={() => void act(() => bridge.use("remote"))}>
                    连到 {targetWords(paired.target)}
                  </button>
                </div>
              </>
            )}
            <div className="setting-line">
              <SettingLabel label="重新连接" hint="断开或中心刚重启时立即重连。" />
              <button disabled={busy || state.mode === "local"} onClick={() => void act(() => bridge.reconnect())}>
                重新连接
              </button>
            </div>
            {bridge.setShareNode && (
              <div className="setting-line">
                <div>
                  <SettingLabel
                    label="把这台电脑作为执行节点"
                    hint="开启后自动接入本机已安装的 CLI，无需手动启动节点。"
                  />
                  {state.mode === "remote" && (state.nodeStatus === "unsupported" || state.nodeStatus === "missing") && (
                    <div className="setting-hint">
                      {state.nodeStatus === "unsupported" && <strong>中心版本偏旧，请先将中心更新到最新版。</strong>}
                      {state.nodeStatus === "missing" && <strong>当前安装包未附带节点程序，请重新安装正式版。</strong>}
                    </div>
                  )}
                </div>
                <div className="row">
                  {state.mode === "remote" && state.nodeStatus && (
                    <span className={`chip small ${state.nodeStatus === "connected" ? "ok" : state.nodeStatus === "unsupported" || state.nodeStatus === "missing" || state.nodeStatus.startsWith("error") ? "danger" : state.nodeStatus === "connecting" ? "warn" : ""}`}>
                      {state.nodeStatus === "connected"
                        ? "已接入"
                        : state.nodeStatus === "connecting"
                          ? "接入中"
                          : state.nodeStatus === "disabled"
                            ? "已关闭"
                            : state.nodeStatus === "unsupported"
                              ? "需更新中心"
                              : state.nodeStatus === "missing"
                                ? "缺少组件"
                                : "离线"}
                    </span>
                  )}
                  <button
                    disabled={busy}
                    onClick={() => void act(() => bridge.setShareNode!(!(state.shareNode ?? true)))}
                  >
                    {(state.shareNode ?? true) ? "关闭" : "开启"}
                  </button>
                </div>
              </div>
            )}
            <div className="setting-line">
              <SettingLabel
                label="忘记这台中心"
                hint={`只移除本机配对；如需吊销，请前往中心「设备」页或运行 crossagents device revoke ${paired.deviceName}。`}
              />
              <button
                type="button"
                className={`ghost small danger ${forget.armed ? "armed" : ""}`}
                data-action="forget"
                disabled={busy}
                onClick={() => forget.click(() => void act(() => bridge.forget()))}
              >
                {forget.armed ? "再点一次忘记" : "忘记"}
              </button>
            </div>
          </div>
          {actionError && <ErrorBox error={actionError} />}
        </section>
      )}

      {remoteClient && <RemoteClientExtras client={remoteClient} />}

      <ExternalMcpSection />
    </>
  );
}

function CurrentSection({ state }: { state: ConnectionState }) {
  const words = connectionWords(state);
  const paired = state.remote;
  const path = paired?.via === "link" ? pathWords(state.tunnel) : undefined;
  return (
    <section className="settings-section">
      <div className="settings-head">
        <h2>现在连的是</h2>
      </div>
      <div className="setting-card">
        <div className="setting-line">
          <div>
            {words.mode === "local" ? (
              <SettingLabel
                label={words.label}
                hint={state.bundledHub ? "后台常驻运行，关闭窗口不中断。" : "此安装包未附带中心，仅可连接远程中心。"}
              />
            ) : (
              <>
                <div className="setting-label">{words.label}</div>
                <div className="setting-hint">
                  {`配对设备：${paired?.deviceName}${paired ? ` · 配对于 ${when(paired.pairedAt)}` : ""}${paired?.via === "link" ? " · 内置打洞" : paired?.via === "direct" ? " · HTTPS 直连" : ""}`}
                </div>
              </>
            )}
            {words.detail && <div className="setting-hint">{words.detail}</div>}
          </div>
          <div className="row">
            {path && (
              <span className={`chip small ${path.word === "直连" ? "ok" : ""}`} title={path.title} data-role="path">
                {path.word}
              </span>
            )}
            <span className={`chip small ${words.tone === "danger" ? "danger" : words.tone === "warn" ? "warn" : words.tone === "ok" ? "ok" : ""}`}>{words.status}</span>
          </div>
        </div>
      </div>
    </section>
  );
}

// ---------------------------------------------------------------------------------------
// Joining a centre.

function JoinSection({ bridge, state }: { bridge: Bridge; state: ConnectionState }) {
  return (
    <section className="settings-section" data-section="join">
      <div className="settings-head">
        <h2 className="title-with-tip">
          {state.remote ? "配对另一台主机" : "连接主机"}
          <InfoTip text="粘贴配对码即可加密连接，无需配置端口。" />
        </h2>
      </div>
      <CodePairForm bridge={bridge} state={state} />
    </section>
  );
}

function CodePairForm({ bridge, state }: { bridge: Bridge; state: ConnectionState }) {
  const remoteClient = window.crossagents?.remoteClient;
  const [code, setCode] = useState("");
  const [name, setName] = useState(state.defaultDeviceName);
  const [busy, setBusy] = useState(false);
  const [scanning, setScanning] = useState(false);
  const [step, setStep] = useState<PairStep>();
  const [failure, setFailure] = useState<{ error: string; next: CodeFailure }>();
  const [now, setNow] = useState(() => new Date());
  useEffect(() => {
    setName((current) => current || state.defaultDeviceName);
  }, [state.defaultDeviceName]);
  // The preview counts down while a code is in the box.
  useEffect(() => {
    if (!code.trim()) return;
    const timer = setInterval(() => setNow(new Date()), 1000);
    return () => clearInterval(timer);
  }, [code]);
  const preview = previewCode(code, now);

  async function pair(e: FormEvent) {
    e.preventDefault();
    if (!preview?.ok || busy) return;
    setBusy(true);
    setFailure(undefined);
    setStep(undefined);
    const off = bridge.onPairStep(setStep);
    try {
      // On success the main process switches mode and reloads this window.
      await bridge.pairCode(code.trim(), name.trim() || state.defaultDeviceName);
    } catch (err) {
      const error = errorText(err);
      setFailure({ error, next: codeFailure(error) });
    } finally {
      off();
      setStep(undefined);
      setBusy(false);
    }
  }

  const index = codeStepIndex(step);
  return (
    <div className="setting-card">
      <form className="form conn-form" onSubmit={pair}>
        <ol className="guide-steps">
          <li>
            <div className="guide-step-title">
              在中心生成配对码
              <InfoTip text="在中心打开「设置 → 连接 → 共享本机」生成；无界面主机运行 crossagents link on && crossagents link invite。" />
            </div>
          </li>
          <li>
            <div className="guide-step-title">{remoteClient ? "粘贴或扫码填入配对码" : "粘贴配对码"}</div>
            {remoteClient && (
              <div className="row" style={{ marginBottom: 8 }}>
                <button type="button" className="ghost small" disabled={busy} onClick={() => setScanning(true)}>
                  扫码填入配对码
                </button>
              </div>
            )}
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
                  ? `中心：${preview.host} · 还剩 ${countdown(preview.expires, now)} 过期 · ${preview.relay ? "经中继可外网连接" : "无中继：仅限局域网"}${preview.lan ? ` · ${preview.lan} 个直连地址` : ""}`
                  : preview.error}
              </div>
            )}
          </li>
          <li>
            <div className="guide-step-title">
              给设备命名并连接
              <InfoTip text="显示在侧边栏和中心的「设备」页，之后可随时改名。" />
            </div>
            <div className="conn-row">
              <Field label="设备名称">
                <input data-field="name" value={name} onChange={(e) => setName(e.target.value)} maxLength={64} disabled={busy} />
              </Field>
            </div>
          </li>
        </ol>
        {busy && (
          <div className="conn-steps" role="status">
            <div>{index >= 0 ? `第 ${index + 1} 步，共 ${CODE_STEPS.length} 步：${CODE_STEPS[index].label}` : "正在开始…"}</div>
            <ol>
              {CODE_STEPS.map((s, i) => (
                <li key={s.key} className={i < index ? "done" : i === index ? "now" : ""}>
                  {s.label}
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
      {scanning && (
        <Suspense fallback={null}>
          <LazyQrScannerModal
            onClose={() => setScanning(false)}
            onScanned={(scanned) => {
              setScanning(false);
              setCode(scanned);
            }}
          />
        </Suspense>
      )}
    </div>
  );
}

// ---------------------------------------------------------------------------------------
// Being the centre.

function HostSection({ state }: { state: ConnectionState }) {
  const support = useFeatureSupport("link");
  if (state.mode === "remote") {
    return (
      <section className="settings-section" data-section="host">
        <div className="settings-head">
          <h2>共享本机</h2>
        </div>
        <div className="notice">
          当前连接远程中心 {state.remote ? targetWords(state.remote.target) : ""}，请在中心本机生成配对码（无界面运行 <code>crossagents link invite</code>）。
        </div>
      </section>
    );
  }
  if (!state.bundledHub) {
    return (
      <section className="settings-section" data-section="host">
        <div className="settings-head">
          <h2>共享本机</h2>
        </div>
        <div className="notice">当前安装包未附带中心，请在中心本机生成配对码后再连接。</div>
      </section>
    );
  }
  if (support.known && !support.show) {
    return (
      <section className="settings-section" data-section="host">
        <div className="settings-head">
          <h2>共享本机</h2>
        </div>
        <div className="notice">中心版本过旧，请升级后再试。</div>
      </section>
    );
  }
  return <HostGuide />;
}

function HostGuide() {
  const [status, setStatus] = useState<LinkStatus>();
  const [invite, setInvite] = useState<LinkInvite>();
  const [inviteLevel, setInviteLevel] = useState<DeviceLevel>("write");
  const [error, setError] = useState<string>();
  const [busy, setBusy] = useState(false);
  const [relay, setRelay] = useState("");
  const [advanced, setAdvanced] = useState(false);
  const [details, setDetails] = useState(false);
  const [showCode, setShowCode] = useState(false);
  const [now, setNow] = useState(() => new Date());
  const relayTouched = useRef(false);

  const load = () =>
    api.linkStatus().then(
      (s) => {
        setStatus(s);
        if (!relayTouched.current) setRelay(s.custom_relay ?? "");
        if (s.custom_relay) {
          setAdvanced(true);
          setDetails(true);
        }
      },
      (e) => setError(errorText(e)),
    );
  useEffect(() => {
    void load();
  }, []);
  // While the relay is not up yet, look again every two seconds.
  useEffect(() => {
    if (status?.state !== "starting") return;
    const timer = setInterval(() => void load(), 2000);
    return () => clearInterval(timer);
  }, [status?.state]);
  useEffect(() => {
    if (!invite) return;
    const timer = setInterval(() => setNow(new Date()), 1000);
    return () => clearInterval(timer);
  }, [invite]);

  async function run<T>(work: () => Promise<T>, then: (value: T) => void) {
    setBusy(true);
    setError(undefined);
    try {
      then(await work());
    } catch (err) {
      setError(err instanceof ApiError && err.status === 403 ? `${errorText(err)}（这个窗口的凭据不到 admin：在中心本机打开这一页）` : errorText(err));
    } finally {
      setBusy(false);
    }
  }

  const turnOn = () => run(() => api.setLink({ enabled: true, relay: relay.trim() || undefined }), setStatus);
  const turnOff = () =>
    run(
      () => api.setLink({ enabled: false }),
      (s) => {
        setStatus(s);
        setInvite(undefined);
      },
    );
  const makeCode = () =>
    run(
      () => api.createLinkInvite(inviteLevel),
      (made) => {
        setInvite(made);
        setShowCode(false);
        setNow(new Date());
        void load();
      },
    );

  const words = entranceWords(status);
  const detailRows = linkDetails(status);
  const on = !!status?.enabled;
  const running = status?.state === "online" || status?.state === "starting";
  const left = invite ? countdown(new Date(invite.expires_at), now) : "";
  const expired = !!invite && !left;
  const tone = words.tone === "danger" ? "danger" : words.tone === "warn" ? "warn" : words.tone === "ok" ? "ok" : "";

  return (
    <section className="settings-section" data-section="host">
      <div className="settings-head">
        <h2 className="title-with-tip">
          共享本机
          <InfoTip text="开启后可生成一次性配对码，其他设备无需配置端口即可连接。" />
        </h2>
      </div>
      <ErrorBox error={error} />
      <div className="setting-card">
        <ol className="guide-steps host-steps">
          <li className={status?.state === "online" ? "done" : "now"}>
            <div className="setting-line guide-line">
              <div>
                <div className="guide-step-title">
                  开启内置打洞 <span className={`chip small ${tone}`} data-role="entrance">{words.word}</span>
                </div>
                {words.detail && <div className="setting-hint">{words.detail}</div>}
              </div>
              <div className="row guide-actions">
                {!on ? (
                  <button className="primary" type="button" data-action="link-on" disabled={busy || !status} onClick={() => void turnOn()}>
                    开启
                  </button>
                ) : (
                  <>
                    <button type="button" data-action="link-restart" disabled={busy} onClick={() => void turnOn()} title="用现在的代理和中继设置重新开启">
                      重新开启
                    </button>
                    <button type="button" data-action="link-off" disabled={busy} onClick={() => void turnOff()}>
                      关闭
                    </button>
                  </>
                )}
              </div>
            </div>
            <details className="link-details" open={details} onToggle={(e) => setDetails(e.currentTarget.open)}>
              <summary>详情</summary>
              {detailRows.length > 0 && (
                <dl className="link-detail-rows">
                  {detailRows.map((row) => (
                    <div key={row.label} title={row.title}>
                      <dt>{row.label}</dt>
                      <dd className={row.mono ? "mono" : undefined}>{row.value}</dd>
                    </div>
                  ))}
                </dl>
              )}
              <label className="field-check">
                <input type="checkbox" checked={advanced} onChange={(e) => setAdvanced(e.target.checked)} disabled={busy} />
                <span>自建中继</span>
                <InfoTip text={`填写自建 iroh-relay 地址后点「${on ? "重新开启" : "开启"}」生效。`} />
              </label>
              {advanced && (
                <Field label="中继地址（留空用公共中继）">
                  <input
                    data-field="relay"
                    value={relay}
                    onChange={(e) => {
                      relayTouched.current = true;
                      setRelay(e.target.value);
                    }}
                    placeholder="https://relay.example.com"
                    disabled={busy}
                    autoComplete="off"
                  />
                </Field>
              )}
            </details>
          </li>
          <li className={!running ? "" : invite && !expired ? "done" : "now"}>
            <div className="setting-line guide-line">
              <div>
                <div className="guide-step-title">
                  生成配对码
                  <InfoTip text="一码一台，30 分钟内有效；中心重启后作废。" />
                </div>
                {(!running || status?.state === "starting") && (
                  <div className="setting-hint">
                    {!running ? "请先开启上一步。" : "中继连接中，当前仅限局域网。"}
                  </div>
                )}
              </div>
              <div className="row guide-actions">
                <div className="segmented small" role="group" aria-label="配对设备权限">
                  <button
                    type="button"
                    className={inviteLevel === "write" ? "active" : ""}
                    aria-pressed={inviteLevel === "write"}
                    disabled={busy}
                    onClick={() => setInviteLevel("write")}
                    title="日常使用：可发起会话与控制 agent"
                  >
                    读写
                  </button>
                  <button
                    type="button"
                    className={inviteLevel === "admin" ? "active" : ""}
                    aria-pressed={inviteLevel === "admin"}
                    disabled={busy}
                    onClick={() => setInviteLevel("admin")}
                    title="完整管理权限：可管账号、开终端、审批扩展"
                  >
                    管理
                  </button>
                </div>
                <button className={running && (!invite || expired) ? "primary" : ""} type="button" data-action="link-invite" disabled={busy || !running} onClick={() => void makeCode()}>
                  {invite ? "再生成一个" : "生成配对码"}
                </button>
              </div>
            </div>
          </li>
          <li className={invite && !expired ? "now" : ""}>
            <div className="guide-step-title">
              扫码或复制配对码
              <InfoTip text="手机端扫码连接；电脑端在「设置 → 连接 → 连接主机」粘贴。" />
            </div>
            {invite && !expired ? (
              <div className="pairing-invite-layout">
                <PairingQr code={invite.code} />
                <div className="pairing-invite-body">
                  <div className={`code-box ${showCode ? "open" : ""}`} data-role="invite">
                    {showCode ? (
                      <textarea className="mono code-input" readOnly value={invite.code} rows={3} onFocus={(e) => e.currentTarget.select()} aria-label="配对码" />
                    ) : (
                      <code className="mono code-line" title={invite.code} aria-label="配对码">
                        {invite.code}
                      </code>
                    )}
                    <CopyButton className="copy" text={invite.code} label="复制" title="复制配对码" />
                    <button type="button" className="ghost small" data-action="code-toggle" onClick={() => setShowCode((v) => !v)}>
                      {showCode ? "收起" : "显示全部"}
                    </button>
                  </div>
                  <div className="setting-hint">
                    还剩 <strong>{left}</strong> 过期 · 单次有效
                  </div>
                </div>
              </div>
            ) : (
              expired && <div className="setting-hint">配对码已过期，请重新生成。</div>
            )}
          </li>
        </ol>
      </div>
    </section>
  );
}

function RemoteClientExtras({ client }: { client: RemoteClientBridge }) {
  const snap = useRemoteSnapshot() ?? client.getSnapshot();
  const [diagBusy, setDiagBusy] = useState(false);
  const [diagItems, setDiagItems] = useState<RemoteRelayDiagItem[] | null>(null);
  const [p2pBusy, setP2pBusy] = useState(false);
  const [pushEndpoint, setPushEndpoint] = useState<string | null>(null);
  const [pushBusy, setPushBusy] = useState(false);
  const [pushNote, setPushNote] = useState<string>();
  const [keepAlive, setKeepAlive] = useState(() => client.getKeepAliveConfig?.());

  useEffect(() => {
    setKeepAlive(client.getKeepAliveConfig?.());
  }, [client, snap]);

  useEffect(() => {
    const refresh = () => setKeepAlive(client.getKeepAliveConfig?.());
    const onVis = () => {
      if (document.visibilityState === "visible") refresh();
    };
    window.addEventListener("focus", refresh);
    document.addEventListener("visibilitychange", onVis);
    return () => {
      window.removeEventListener("focus", refresh);
      document.removeEventListener("visibilitychange", onVis);
    };
  }, [client]);
  useEffect(() => {
    void client.getCurrentPushEndpoint().then(setPushEndpoint);
  }, [client]);

  const pushSupport = client.getPushSupport();
  const isConnected = snap.phase === "connected";
  const ls = snap.linkStatus;
  const p2pBadge =
    ls?.kind === "p2p"
      ? (ls.p2pInfo
          ? [
              ls.p2pInfo.ipFamily !== "unknown" ? ls.p2pInfo.ipFamily : null,
              ls.p2pInfo.localType !== "unknown" || ls.p2pInfo.remoteType !== "unknown"
                ? `${ls.p2pInfo.localType} ↔ ${ls.p2pInfo.remoteType}`
                : null,
              ls.p2pInfo.rttMs > 0 ? `${ls.p2pInfo.rttMs}ms` : null,
            ]
              .filter(Boolean)
              .join(" · ") || "P2P 直连"
          : "P2P 直连")
      : ls?.p2pState === "connecting"
        ? "直连中…"
        : ls?.kind === "relay"
          ? "已回退中继"
          : undefined;
  const p2pNote = ls?.kind === "p2p" ? (ls.p2pInfo ? undefined : ls.p2pNote) : ls?.p2pNote;

  async function togglePush() {
    if (pushBusy || !isConnected) return;
    setPushBusy(true);
    setPushNote(undefined);
    try {
      if (pushEndpoint) {
        await client.disableWebPush();
        setPushEndpoint(null);
        setPushNote("已关闭本机锁屏推送提醒。");
      } else {
        const ep = await client.enableWebPush();
        setPushEndpoint(ep);
        setPushNote("锁屏推送已开启！有待办审批或完成提醒时会自动推送。");
      }
    } catch (err) {
      setPushNote(err instanceof Error ? err.message : String(err));
    } finally {
      setPushBusy(false);
    }
  }

  async function testPush() {
    if (pushBusy || !isConnected) return;
    setPushBusy(true);
    setPushNote(undefined);
    try {
      const res = await client.sendTestPush(pushEndpoint);
      setPushNote(
        res.sent > 0 ? "测试推送已发出，请留意锁屏/顶部横幅通知。" : "推送未能送达，请确认中心网络可访问推送服务。",
      );
    } catch (err) {
      setPushNote(err instanceof Error ? err.message : String(err));
    } finally {
      setPushBusy(false);
    }
  }

  return (
    <>
      <section className="settings-section" data-section="remote-diag">
        <div className="settings-head">
          <h2>传输与中继诊断</h2>
        </div>
        <div className="setting-card">
          {snap.pairing?.relay && (
            <div className="setting-line">
              <div>
                <div className="setting-label">当前中继节点</div>
                <div className="setting-hint mono">{relayHostLabel(snap.connectedRelay ?? snap.pairing.relay)}</div>
              </div>
              {p2pBadge && (
                <span className={`chip small ${ls?.kind === "p2p" ? "ok" : ls?.p2pState === "fallback" ? "warn" : ""}`}>
                  {p2pBadge}
                </span>
              )}
              {p2pNote && <div className="p2p-diag-note">{p2pNote}</div>}
            </div>
          )}
          <div className="setting-line">
            <SettingLabel
              label="链路测试与修复"
              hint="测量公共中继延迟，或尝试升级到 P2P 直连。"
            />
            <div className="row">
              {snap.pairing?.mode === "iroh" && isConnected && (
                <button
                  type="button"
                  disabled={p2pBusy || ls?.p2pState === "connecting"}
                  onClick={async () => {
                    setP2pBusy(true);
                    try {
                      await client.retryP2p();
                    } finally {
                      setP2pBusy(false);
                    }
                  }}
                >
                  {p2pBusy || ls?.p2pState === "connecting" ? "直连中…" : ls?.kind === "p2p" ? "测 RTT" : "尝试直连"}
                </button>
              )}
              <button
                type="button"
                disabled={diagBusy}
                onClick={async () => {
                  setDiagBusy(true);
                  try {
                    setDiagItems(await client.runRelayDiagnostics(snap.pairing?.relay));
                  } finally {
                    setDiagBusy(false);
                  }
                }}
              >
                {diagBusy ? "测速中…" : "测试中继连通性"}
              </button>
            </div>
          </div>
          {diagItems && (
            <div className="pairing-diag-box mono" style={{ marginTop: 10 }}>
              {diagItems.map((item) => (
                <div key={item.url} className="pairing-diag-item">
                  <div className="pairing-diag-host">{item.host}</div>
                  <div style={{ color: item.wsOk ? "var(--ok-text)" : "var(--danger-text)" }}>
                    HTTPS {item.httpOk ? `${item.httpMs}ms` : item.httpDetail} · WSS{" "}
                    {item.wsOk ? `${item.wsMs}ms (${item.wsDetail})` : item.wsDetail}
                  </div>
                </div>
              ))}
            </div>
          )}
        </div>
      </section>

      {client.platform === "android" && keepAlive?.supported && (
        <section className="settings-section" data-section="remote-keepalive">
          <div className="settings-head">
            <h2>后台保活</h2>
          </div>
          <div className="setting-card">
            <div className="setting-line">
              <SettingLabel
                label="后台保活连接"
                hint="切到后台时通过常驻通知保持连接不断开；关闭后切后台可能断连。"
              />
              <button
                type="button"
                role="switch"
                aria-checked={keepAlive.enabled}
                aria-label="后台保活连接"
                className={`toggle${keepAlive.enabled ? " on" : ""}`}
                onClick={() => {
                  client.setKeepAliveEnabled?.(!keepAlive.enabled);
                  setKeepAlive(client.getKeepAliveConfig?.());
                }}
              >
                <span />
              </button>
            </div>
            <div className="setting-line">
              <SettingLabel
                label="系统省电白名单"
                hint="放行后台运行，小米/华为/OPPO/vivo 等系统建议开启。"
              />
              <div className="row">
                <span className={`chip small ${keepAlive.ignoringBatteryOptimizations ? "ok" : ""}`}>
                  {keepAlive.ignoringBatteryOptimizations ? "已放行" : "建议开启"}
                </span>
                {!keepAlive.ignoringBatteryOptimizations && (
                  <button
                    type="button"
                    className="ghost small"
                    onClick={() => client.requestIgnoreBatteryOptimizations?.()}
                  >
                    去设置
                  </button>
                )}
              </div>
            </div>
          </div>
        </section>
      )}

      {client.platform === "web" && (
        <section className="settings-section" data-section="remote-push">
          <div className="settings-head">
            <h2>PWA 推送与更新</h2>
          </div>
          <div className="setting-card">
            <div className="setting-line">
              <SettingLabel
                label="锁屏审批提醒（Web Push）"
                hint="后台或锁屏时接收待办审批与完成通知，仅发送提醒不泄露隐私。"
              />
              <span className={`chip small ${pushEndpoint ? "ok" : ""}`}>{pushEndpoint ? "已开启" : "未开启"}</span>
            </div>
            {!pushSupport.supported ? (
              <div className="notice">{pushSupport.reason}</div>
            ) : (
              <div className="setting-line">
                {pushNote ? <div className="setting-hint">{pushNote}</div> : <span className="spacer" />}
                <div className="row">
                  <button
                    type="button"
                    className={pushEndpoint ? undefined : "primary"}
                    disabled={pushBusy || !isConnected}
                    onClick={() => void togglePush()}
                  >
                    {pushBusy ? "处理中…" : pushEndpoint ? "关闭推送" : "开启推送"}
                  </button>
                  {pushEndpoint && (
                    <button type="button" disabled={pushBusy || !isConnected} onClick={() => void testPush()}>
                      发送测试通知
                    </button>
                  )}
                </div>
              </div>
            )}
            <div className="setting-line">
              <SettingLabel
                label="刷新前端缓存"
                hint="清空页面缓存并强制加载最新版本，已配对凭据保留。"
              />
              <button type="button" onClick={() => void client.forceRefreshPwa()}>
                强制更新前端
              </button>
            </div>
          </div>
        </section>
      )}
    </>
  );
}
