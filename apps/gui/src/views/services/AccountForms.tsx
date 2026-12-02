import { useState, type FormEvent } from "react";
import { api, errorText } from "../../api";
import { parseModelList, RELAY_VENDORS } from "../../lib/accounts";
import { vendorName } from "../../lib/brands";
import { hubSubject, type HubPerspective } from "../../lib/perspective";
import { ErrorBox, Field } from "../../ui";

function suggestAccountId(provider: string, label: string, existingIds: readonly string[]): string {
  const existing = new Set(existingIds);
  const asciiSlug = label
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");
  const prov = provider
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9-]+/g, "");
  let base = prov || "account";
  if (asciiSlug && asciiSlug !== prov) {
    base = asciiSlug.startsWith(`${prov}-`) ? asciiSlug : `${base}-${asciiSlug}`;
  } else if (existing.has(base)) {
    base = `${base}-work`;
  }
  if (!existing.has(base)) return base;
  for (let i = 2; i < 100; i++) {
    const candidate = `${base}-${i}`;
    if (!existing.has(candidate)) return candidate;
  }
  return `${base}-${Date.now()}`;
}

type AccountKind = "login" | "relay";

/** 地址 · Key · 可用模型: a relay's fields, the same when adding and when editing. */
export function RelayFields({
  base,
  onBase,
  keyValue,
  onKey,
  keyPlaceholder,
  keyHint,
  models,
  onModels,
}: {
  base: string;
  onBase: (v: string) => void;
  keyValue: string;
  onKey: (v: string) => void;
  keyPlaceholder: string;
  keyHint?: string;
  models: string;
  onModels: (v: string) => void;
}) {
  return (
    <>
      <Field label="地址" hint="中转的 API 地址，含版本路径">
        <input
          value={base}
          onChange={(e) => onBase(e.target.value)}
          required
          inputMode="url"
          autoComplete="off"
          spellCheck={false}
          placeholder="https://relay.example.com/v1"
        />
      </Field>
      <Field label="Key" hint={keyHint ? `${keyHint}；只存在主机本地，不会再显示` : "只存在主机本地，不会再显示"}>
        <input
          type="password"
          value={keyValue}
          onChange={(e) => onKey(e.target.value)}
          autoComplete="new-password"
          spellCheck={false}
          placeholder={keyPlaceholder}
        />
      </Field>
      <div className="account-form-wide">
        <Field label="可用模型" hint="选填，一行一个；留空用该服务自带的模型列表">
          <textarea value={models} onChange={(e) => onModels(e.target.value)} rows={3} spellCheck={false} placeholder="claude-sonnet-4-5" />
        </Field>
      </div>
    </>
  );
}

export function AddAccount({
  provider,
  existingIds = [],
  perspective,
  onDone,
}: {
  provider: string;
  existingIds?: string[];
  perspective: HubPerspective;
  onDone: () => void;
}) {
  const relayable = RELAY_VENDORS.includes(provider);
  const [kind, setKind] = useState<AccountKind>("login");
  const [label, setLabel] = useState("");
  const [base, setBase] = useState("");
  const [key, setKey] = useState("");
  const [models, setModels] = useState("");
  const [error, setError] = useState<string>();
  const [busy, setBusy] = useState(false);
  const relay = relayable && kind === "relay";

  async function submit(e: FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError(undefined);
    try {
      const account = await api.createAccount({
        id: suggestAccountId(relay ? `${provider}-relay` : provider, label, existingIds),
        provider,
        label: label.trim() || null,
        home: null,
        ...(relay ? { api: { base_url: base.trim(), key: key.trim(), models: parseModelList(models) } } : {}),
      });
      // A fresh login home starts logged out: open the login right away.
      if (!relay) {
        const started = await api.login(account.id);
        if (started.url) window.open(started.url, "_blank");
      }
      onDone();
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  }

  const ready = relay ? Boolean(label.trim() && base.trim() && key.trim()) : true;

  return (
    <form className="card form account-form" onSubmit={submit}>
      {relayable && (
        <div className="segmented small" role="radiogroup" aria-label="账号类型">
          {(
            [
              ["login", "登录账号", `打开 ${vendorName(provider)} 的登录页`],
              ["relay", "中转 / API", "填中转地址和 Key，不用登录"],
            ] as const
          ).map(([value, text, tip]) => (
            <button
              key={value}
              type="button"
              role="radio"
              aria-checked={kind === value}
              className={kind === value ? "active" : undefined}
              title={tip}
              onClick={() => setKind(value)}
            >
              {text}
            </button>
          ))}
        </div>
      )}
      <div className="account-form-fields">
        <Field
          label="名称"
          hint={perspective.remote ? `账号存在 ${hubSubject(perspective)} 上` : undefined}
        >
          <input
            value={label}
            onChange={(e) => setLabel(e.target.value)}
            required={relay}
            placeholder={relay ? "公司中转" : "工作账号"}
          />
        </Field>
        {relay && (
          <RelayFields
            base={base}
            onBase={setBase}
            keyValue={key}
            onKey={setKey}
            keyPlaceholder="sk-…"
            models={models}
            onModels={setModels}
          />
        )}
      </div>
      <ErrorBox error={error} />
      <div className="row">
        <button type="submit" className="primary" disabled={busy || !ready} title={relay ? undefined : "添加后打开登录页"}>
          {busy ? "添加中…" : relay ? "添加" : "添加并登录"}
        </button>
        <button type="button" className="ghost" onClick={onDone}>
          取消
        </button>
      </div>
    </form>
  );
}
