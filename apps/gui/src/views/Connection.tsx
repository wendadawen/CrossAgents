// 设置 → 连接 (docs/MULTI-NODE.md §4.3, §14): which hub this window talks to, and two guided ways
// to join two machines: this one is the centre (turn on the built-in hole punching and hand out
// a one-time pairing code), or this one joins a centre (paste the code, or pair over SSH). The
// token never reaches this page: pairing runs in the main process (`bridge.connection`), and a
// switch reloads the window.

import { lazy, Suspense, useEffect, useRef, useState, type FormEvent } from "react";
import type { DeviceLevel } from "@bindings/DeviceLevel";
import type { LinkInvite } from "@bindings/LinkInvite";
import type { LinkStatus } from "@bindings/LinkStatus";
import type { ConnectionState, CrossAgentsBridge, PairStep, RemoteClientBridge, RemoteClientSnapshot, RemoteRelayDiagItem } from "../bridge";
import { ApiError, api, errorText } from "../api";
import { CopyButton, ErrorBox, Field } from "../components";
import { connectionWords, targetWords } from "../lib/connection";
import { CODE_STEPS, codeFailure, codeStepIndex, countdown, entranceWords, linkDetails, pathWords, previewCode, type CodeFailure } from "../lib/link";
import { useConnectionState } from "../lib/useConnection";
import { useFeatureSupport } from "../lib/features";
import { useArmed } from "../parts";
import { when } from "../lib/time";
import { PairingQr } from "../PairingQr";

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
  // A plain browser tab has no main process: no token storage, no SSH, so no remote hub.
  if (!bridge) {
    return (
      <section className="settings-section">
        <p className="settings-lead">
          这个页面开在浏览器里，只能连同地址上的 hub，也只能连本机。配对远程中心要用桌面版：设备 token 保存在桌面版的主进程里，隧道也由它维持。
        </p>
      </section>
    );
  }
  if (!state) return <p className="settings-lead">正在读取连接状态…</p>;
  return <ConnectionForm bridge={bridge} state={state} />;
}

/** What the person came to do: join a centre, or let other machines join this one. */
type Goal = "join" | "host";

function ConnectionForm({ bridge, state }: { bridge: Bridge; state: ConnectionState }) {
  const remoteClient = window.crossagents?.remoteClient;
  const paired = state.remote;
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
      <CurrentSection state={state} />

      {!remoteClient && (
        <section className="settings-section" data-section="guide">
          <div className="settings-head">
            <h2>要做什么</h2>
          </div>
          <div className="guide-goals" role="tablist" aria-label="要做什么">
            <button type="button" role="tab" aria-selected={goal === "join"} className={goal === "join" ? "active" : ""} data-action="goal-join" onClick={() => setGoal("join")}>
              <span className="guide-goal-title">连接主机</span>
              <span className="guide-goal-hint">连到另一台电脑上的主机，并自动接入本机的 codex / claude 等 agent</span>
            </button>
            <button type="button" role="tab" aria-selected={goal === "host"} className={goal === "host" ? "active" : ""} data-action="goal-host" onClick={() => setGoal("host")}>
              <span className="guide-goal-title">共享本机</span>
              <span className="guide-goal-hint">将本机作为主机，生成配对码给其他设备</span>
            </button>
          </div>
        </section>
      )}

      {remoteClient || goal === "join" ? <JoinSection bridge={bridge} state={state} /> : <HostSection state={state} />}
      {bridge.importPairing && <PairingTransfer bridge={bridge} />}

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
                  {paired.via === "link" ? " · 配对码（内置打洞）" : paired.via === "direct" ? " · HTTPS 直连" : " · SSH 隧道"}
                </div>
              </div>
            </div>
            {!remoteClient && (
              <>
                <div className="setting-line">
                  <div>
                    <div className="setting-label">切回本机</div>
                    <div className="setting-hint">{state.bundledHub ? "换回这台电脑上的 hub。切换会整页重新加载。" : "这个安装包不带 hub，只能连接另一台电脑上的 hub"}</div>
                  </div>
                  <button disabled={busy || state.mode === "local" || !state.bundledHub} onClick={() => void act(() => bridge.use("local"))}>
                    切回本机
                  </button>
                </div>
                <div className="setting-line">
                  <div>
                    <div className="setting-label">连到 {targetWords(paired.target)}</div>
                    <div className="setting-hint">换回这台中心。切换会整页重新加载。</div>
                  </div>
                  <button disabled={busy || state.mode === "remote"} onClick={() => void act(() => bridge.use("remote"))}>
                    连到 {targetWords(paired.target)}
                  </button>
                </div>
              </>
            )}
            <div className="setting-line">
              <div>
                <div className="setting-label">重新连接</div>
                <div className="setting-hint">{paired.via === "link" || paired.via === "direct" ? "连接断了、或中心刚开机，用这个立刻再试一次。" : "隧道断了、或你刚在中心的「设备」页放行了它，用这个立刻再试一次。"}</div>
              </div>
              <button disabled={busy || state.mode === "local"} onClick={() => void act(() => bridge.reconnect())}>
                重新连接
              </button>
            </div>
            {bridge.setShareNode && (
              <div className="setting-line">
                <div>
                  <div className="setting-label">把这台电脑作为执行节点</div>
                  <div className="setting-hint">
                    开启后，连上中心时会自动识别并接入本机已安装的 codex / claude 等 CLI，无需手动开终端运行节点。
                    {state.mode === "remote" && state.nodeStatus === "unsupported" && (
                      <> <strong>中心版本偏旧，请先将中心更新到最新版。</strong></>
                    )}
                    {state.mode === "remote" && state.nodeStatus === "missing" && (
                      <> <strong>当前安装包未附带节点程序，请重新安装正式版。</strong></>
                    )}
                  </div>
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
              <div>
                <div className="setting-label">忘记这台中心</div>
                <div className="setting-hint">
                  只删掉这台电脑上的配对，<strong>不会吊销</strong>中心上的设备。要吊销，去中心设置里的「设备」页，或在中心运行 <code>crossagents device revoke {paired.deviceName}</code>。
                </div>
              </div>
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
    </>
  );
}

function PairingTransfer({ bridge }: { bridge: Bridge }) {
  const [key, setKey] = useState("");
  const [file, setFile] = useState<File>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();

  async function run(action: () => Promise<void>) {
    setBusy(true);
    setError(undefined);
    try { await action(); } catch (err) { setError(errorText(err)); }
    finally { setBusy(false); }
  }

  return (
    <section className="settings-section">
      <div className="settings-head"><h2>迁移已有配对</h2></div>
      <div className="setting-card">
        <div className="setting-line">
          <div>
            <div className="setting-label">导入旧客户端的配对</div>
            <div className="setting-hint">选择加密文件并粘贴迁移密钥。导入成功后会替换当前配对。</div>
          </div>
        </div>
        {bridge.importPairing && (
          <form className="setting-line" onSubmit={(event) => {
            event.preventDefault();
            if (!file || !key) return;
            void run(async () => {
              if (file.size > 64 * 1024) throw new Error("配对文件超过 64 KiB");
              await bridge.importPairing!(await file.text(), key);
              setKey("");
            });
          }}>
            <input type="file" accept=".json,application/json" aria-label="配对迁移文件" onChange={(event) => setFile(event.target.files?.[0])} />
            <input type="password" autoComplete="off" placeholder="迁移密钥" aria-label="迁移密钥" value={key} onChange={(event) => setKey(event.target.value)} />
            <button disabled={busy || !file || !key.trim()}>导入配对</button>
          </form>
        )}
      </div>
      <ErrorBox error={error} />
    </section>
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
            <div className="setting-label">{words.label}</div>
            <div className="setting-hint">
              {words.mode === "local"
                ? state.bundledHub
                  ? "本机的 hub：它就在这台电脑上，退出 GUI 也照常运行。"
                  : "这个安装包不带 hub，只能连接另一台电脑上的 hub"
                : `配对的设备：${paired?.deviceName}${paired ? ` · 配对于 ${when(paired.pairedAt)}` : ""}${paired?.via === "link" ? " · 内置打洞" : paired?.via === "direct" ? " · HTTPS 直连" : ""}`}
            </div>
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
        <h2>{state.remote ? "配对另一台主机" : "连接主机"}</h2>
      </div>
      <CodePairForm bridge={bridge} state={state} />
      <div className="notice">
        配对拿到的是 <strong>write（读写）</strong> 设备：write 能让 agent 在中心上执行命令（agent 默认自动执行），所以只配对你自己的机器。开终端、批准扩展、改 agent 权限要 <strong>admin（管理）</strong> 级别，write 设备在这些入口会被 hub 拒绝。
      </div>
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
            <div className="guide-step-title">在主机那台电脑上生成配对码</div>
            <div className="setting-hint">
              打开主机电脑上的 CrossAgents → 设置 →「连接」→「共享本机」，开启内置打洞后点「生成配对码」，再点「复制」。没有界面的主机，在终端运行 <code>crossagents link on</code>，再运行 <code>crossagents link invite</code>。
            </div>
          </li>
          <li>
            <div className="guide-step-title">把配对码粘贴到这里{remoteClient ? "，或点击扫码" : ""}</div>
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
                  ? `中心：${preview.host} · 还剩 ${countdown(preview.expires, now)} 过期 · ${preview.relay ? "经中继能从外网连" : "码里没有中继：只能在同一局域网里连"}${preview.lan ? ` · 带 ${preview.lan} 个直连地址` : ""}`
                  : preview.error}
              </div>
            )}
          </li>
          <li>
            <div className="guide-step-title">给这台电脑起个名字，然后连接</div>
            <div className="conn-row">
              <Field label="这台电脑的名字（会显示在侧边栏和中心的「设备」页）">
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
          {busy ? (
            <span className="setting-hint">打洞第一次连上可能要十几秒；打不通时会经中继。</span>
          ) : (
            <span className="setting-hint">无需开端口、无需额外配置；配对码只能用一次。</span>
          )}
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
          这个窗口现在连的是远程主机 {state.remote ? targetWords(state.remote.target) : ""}。要让别的电脑也连进那台主机，在主机那台电脑上打开这一页；没有界面的主机，在它的终端里运行 <code>crossagents link on</code>，再运行 <code>crossagents link invite</code>。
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
        <div className="notice">这个安装包不带 hub，这台电脑不能作为主机。在跑 hub 的那台电脑上打开这一页生成配对码，再回到这里选「连接主机」。</div>
      </section>
    );
  }
  if (support.known && !support.show) {
    return (
      <section className="settings-section" data-section="host">
        <div className="settings-head">
          <h2>共享本机</h2>
        </div>
        <div className="notice">这台的 hub 版本没有内置打洞，请更新 CrossAgents 后再来。</div>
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
        <h2>共享本机</h2>
      </div>
      <p className="settings-lead">无需开端口：开启内置打洞，生成一次性配对码，在另一台电脑上粘贴即可。</p>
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
                自建中继
              </label>
              {advanced && (
                <Field label="中继地址（留空用 n0 的公共中继）">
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
              {advanced && <div className="setting-hint">在国内的云服务器上跑一个 iroh-relay，填好后点「{on ? "重新开启" : "开启"}」；配对码会带上它。</div>}
            </details>
          </li>
          <li className={!running ? "" : invite && !expired ? "done" : "now"}>
            <div className="setting-line guide-line">
              <div>
                <div className="guide-step-title">生成配对码</div>
                <div className="setting-hint">
                  {!running
                    ? "先开启上一步。"
                    : status?.state === "starting"
                      ? "中继还没连上：现在的码只能在同一局域网里用。"
                      : "一码一台，30 分钟内有效；hub 重启后作废。"}
                </div>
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
                    title="自己的主力设备：出差时也能管中心账号、开终端、审批扩展"
                  >
                    管理（主力设备）
                  </button>
                </div>
                <button className={running && (!invite || expired) ? "primary" : ""} type="button" data-action="link-invite" disabled={busy || !running} onClick={() => void makeCode()}>
                  {invite ? "再生成一个" : "生成配对码"}
                </button>
              </div>
            </div>
          </li>
          <li className={invite && !expired ? "now" : ""}>
            <div className="guide-step-title">在另一台电脑粘贴，或用手机扫码</div>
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
                    还剩 <strong>{left}</strong> 过期，只能用一次。
                  </div>
                  <div className="setting-hint">
                    <strong>手机端（Android / iPhone PWA）</strong>：在 iPhone Safari 打开你的 CrossAgents 网页版并「添加到主屏幕」，或在 Android 客户端点「扫码」扫描左侧二维码。
                  </div>
                  <div className="setting-hint">
                    <strong>电脑端</strong>：设置 →「连接」→「连接主机」，粘贴配对码后点「连接」。只发给你自己的设备。
                  </div>
                </div>
              </div>
            ) : (
              <div className="setting-hint">{expired ? "刚才的配对码已经过期，重新生成一个。" : "生成配对码后，在这里扫码或复制。"}</div>
            )}
          </li>
        </ol>
      </div>
      <div className="notice">连进来的电脑会出现在「设备」页，在那里可以随时切换权限级别（如把已连的 Mac 升为「管理」）或吊销。点「关闭」后谁都连不进来，没用掉的配对码也作废。</div>
    </section>
  );
}

function RemoteClientExtras({ client }: { client: RemoteClientBridge }) {
  const [snap, setSnap] = useState<RemoteClientSnapshot>(() => client.getSnapshot());
  const [diagBusy, setDiagBusy] = useState(false);
  const [diagItems, setDiagItems] = useState<RemoteRelayDiagItem[] | null>(null);
  const [p2pBusy, setP2pBusy] = useState(false);
  const [pushEndpoint, setPushEndpoint] = useState<string | null>(null);
  const [pushBusy, setPushBusy] = useState(false);
  const [pushNote, setPushNote] = useState<string>();

  useEffect(() => client.onSnapshot(setSnap), [client]);
  useEffect(() => {
    void client.getCurrentPushEndpoint().then(setPushEndpoint);
  }, [client]);

  const pushSupport = client.getPushSupport();
  const isConnected = snap.phase === "connected";
  const ls = snap.linkStatus;
  const p2pDetail =
    ls?.kind === "p2p" && ls.p2pInfo
      ? [
          ls.p2pInfo.ipFamily !== "unknown" ? ls.p2pInfo.ipFamily : null,
          ls.p2pInfo.localType !== "unknown" || ls.p2pInfo.remoteType !== "unknown"
            ? `${ls.p2pInfo.localType} ↔ ${ls.p2pInfo.remoteType}`
            : null,
          ls.p2pInfo.rttMs > 0 ? `${ls.p2pInfo.rttMs}ms` : null,
        ]
          .filter(Boolean)
          .join(" · ")
      : ls?.p2pNote;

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
              {p2pDetail && <span className={`chip small ${ls?.kind === "p2p" ? "ok" : ""}`}>{p2pDetail}</span>}
            </div>
          )}
          <div className="setting-line">
            <div>
              <div className="setting-label">链路测试与修复</div>
              <div className="setting-hint">测量公共中继延迟，或尝试升级到更低延迟的 P2P 直连。</div>
            </div>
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

      {client.platform === "web" && (
        <section className="settings-section" data-section="remote-push">
          <div className="settings-head">
            <h2>PWA 推送与更新</h2>
          </div>
          <div className="setting-card">
            <div className="setting-line">
              <div>
                <div className="setting-label">免费锁屏审批提醒（Web Push）</div>
                <div className="setting-hint">仅提示「有一项待处理」，不泄露命令或仓库隐私。</div>
              </div>
              <span className={`chip small ${pushEndpoint ? "ok" : ""}`}>{pushEndpoint ? "已开启" : "未开启"}</span>
            </div>
            {!pushSupport.supported ? (
              <div className="notice">{pushSupport.reason}</div>
            ) : (
              <div className="setting-line">
                <div className="setting-hint">{pushNote ?? "开启后在后台或锁屏时也能及时收到需要审批的操作通知。"}</div>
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
              <div>
                <div className="setting-label">刷新前端缓存</div>
                <div className="setting-hint">清空 Service Worker 页面缓存并强制加载最新版本（已配对凭据保留）。</div>
              </div>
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
