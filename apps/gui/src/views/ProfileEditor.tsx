import { useEffect, useRef, useState, type FormEvent } from "react";
import type { Agent } from "@bindings/Agent";
import type { AgentProfile } from "@bindings/AgentProfile";
import { api, errorText } from "../api";
import { Avatar } from "../components";
import { usePlugins } from "../hub";
import { useOperation } from "../lib/features";
import { prettyModel } from "../lib/models";
import { permissionOf, type PermissionChoice } from "../lib/permission";
import { cursorMode, reasoningModels, usesVariantReasoning } from "../lib/reasoning";
import { AVATAR_COLORS } from "../lib/text";
import { hubSubject, useHubPerspective } from "../lib/usePerspective";
import { useArmed } from "../parts";
import { PermissionPicks } from "../permissionPicks";
import { ErrorBox, Field, InfoTip } from "../ui";

/** Edits an agent's card: name, face, model. Agents are made by the start page or by a lead. */
export function ProfileEditor({ agent, onDone, focusPermission }: { agent: Agent; onDone: () => void; focusPermission?: boolean }) {
  const perspective = useHubPerspective();
  const plugins = usePlugins();
  const [profile, setProfile] = useState<AgentProfile>(agent.profile);
  const [model, setModel] = useState<string>();
  const [name, setName] = useState(agent.name);
  const [error, setError] = useState<string>();
  const [busy, setBusy] = useState(false);
  const remove = useArmed();
  const models = plugins.data?.find((p) => p.name === agent.plugin)?.models ?? [];
  const modelValue = model ?? agent.model ?? "";
  const claudeLike = agent.plugin === "claude" || agent.plugin === "codebuddy";
  const savedSources = settingSourcesOf(agent);
  const [sources, setSources] = useState<string | null>(savedSources);
  const savedHooks = allowHooksOf(agent);
  const [hooks, setHooks] = useState(savedHooks);
  const savedPermission = permissionOf(agent);
  const [permission, setPermission] = useState<PermissionChoice>(savedPermission);
  // Settings (permission, hooks, setting sources) are admin since #retier; a write device's 403
  // greys these fields with the hub's reason instead of failing on save.
  const settings = useOperation("agent.settings");
  const settingsDenied = settings.refused ? `改 agent 的设置需要「管理」（admin）级别，这个凭据不够。hub 说：${settings.reason}` : undefined;
  const permissionRef = useRef<HTMLDivElement>(null);
  const set = (patch: Partial<AgentProfile>) => setProfile((p) => ({ ...p, ...patch }));
  const preview = { ...agent, name: name.trim() || agent.name, profile } as Agent;

  // Arriving from a card's 「去设置权限」: the choice is the point of opening this form.
  useEffect(() => {
    if (!focusPermission) return;
    const el = permissionRef.current;
    if (!el) return;
    el.scrollIntoView({ block: "center" });
    el.querySelector<HTMLInputElement>("input:checked:not(:disabled)")?.focus();
  }, [focusPermission]);

  async function submit(e: FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError(undefined);
    try {
      // By id: a rename in the same save must not lose the agent.
      if (name.trim() && name.trim() !== agent.name) await api.renameAgent(agent.id, name.trim());
      await api.updateProfile(agent.id, profile);
      if ((modelValue.trim() || null) !== agent.model) await api.setModel(agent.id, modelValue.trim() || null);
      const settingsChanged =
        !settingsDenied &&
        ((claudeLike && (sources !== savedSources || hooks !== savedHooks)) ||
          permission !== savedPermission);
      if (settingsChanged) {
        await api.agentSettings(agent.id, {
          // A plugin that reads no settings files keeps whatever it had; the field is required.
          setting_sources: claudeLike ? sources : savedSources,
          ...(claudeLike ? { allow_hooks: hooks } : {}),
          permission,
        });
      }
      onDone();
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <form className="card form editor" onSubmit={submit}>
      <div className="editor-who">
        <Avatar agent={preview} size={44} />
        <div className="editor-face">
          <div className="row" style={{ gap: 8, alignItems: "flex-start" }}>
            <Field label="名字" hint={agent.name_source === "generated" ? "自动起的，可以改" : undefined}>
              <input value={name} onChange={(e) => setName(e.target.value)} maxLength={32} placeholder="Luna" />
            </Field>
            <Field label="头像" hint="emoji 或两个字母">
              <input value={profile.avatar ?? ""} onChange={(e) => set({ avatar: e.target.value })} placeholder="🎨" maxLength={8} />
            </Field>
          </div>
          <div className="swatches" role="radiogroup" aria-label="头像颜色">
            {AVATAR_COLORS.map((c) => (
              <button
                type="button"
                key={c}
                className={`swatch av-${c} ${profile.color === c ? "on" : ""}`}
                onClick={() => set({ color: profile.color === c ? null : c })}
                aria-label={c}
                aria-checked={profile.color === c}
                role="radio"
              />
            ))}
          </div>
        </div>
      </div>

      <ModelField value={modelValue} models={reasoningModels(agent.plugin, models, modelValue)} plugin={agent.plugin} onChange={setModel} />
      {claudeLike && (
        <Field
          label={agent.plugin === "codebuddy" ? "读取 CodeBuddy 设置" : "读取 Claude 设置"}
          hint={`${agent.plugin === "codebuddy" ? SOURCES_LABEL.codebuddy : SOURCES_LABEL.claude}；保存后空闲会话重启生效。`}
        >
          <select value={sources ?? "default"} disabled={!!settingsDenied} title={settingsDenied} onChange={(e) => setSources(e.target.value === "default" ? null : e.target.value)}>
            {(agent.plugin === "codebuddy" ? codebuddySourcesFor(hubSubject(perspective)) : settingSourcesFor(hubSubject(perspective))).map((s) => (
              <option key={s.value} value={s.value}>
                {s.label}
              </option>
            ))}
          </select>
        </Field>
      )}
      {claudeLike && (
        <label className="field-check" title={settingsDenied} style={settingsDenied ? { opacity: 0.55 } : undefined}>
          <input type="checkbox" checked={hooks} disabled={!!settingsDenied} onChange={(e) => setHooks(e.target.checked)} />
          <span>允许 hooks（默认关闭）</span>
          <InfoTip text="允许运行设置文件中的自定义命令（不经主机审批）。" />
        </label>
      )}
      {/* The agent's own answer for dangerous actions, over the run's approvals (perm-hub). */}
      <div className="field">
        <span className="field-label">
          权限
          <InfoTip text="危险操作怎么处理" />
        </span>
        <PermissionPicks
          value={permission}
          onChange={setPermission}
          plugin={agent.plugin}
          groupRef={permissionRef}
          radioName={`permission-${agent.id}`}
        />
      </div>

      <ErrorBox error={error ?? plugins.error} />
      <div className="row">
        <button type="submit" className="primary" disabled={busy}>
          保存
        </button>
        <button type="button" className="ghost" onClick={() => onDone()}>
          取消
        </button>
        <div className="spacer" />
        <button
          type="button"
          className={`danger ${remove.armed ? "armed" : ""}`}
          disabled={busy}
          onClick={() =>
            remove.click(() =>
              api.deleteAgent(agent.id).then(
                () => onDone(),
                (err) => setError(errorText(err)),
              ),
            )
          }
        >
          {remove.armed ? `再点一次移除 @${agent.name}` : "移除"}
        </button>
      </div>
    </form>
  );
}

/**
 * Which of Claude Code's settings an agent loads: presets of
 * `config.setting_sources`. With none, the hub still gives it the project's rules.
 */
const settingSourcesFor = (subject: string) => [
  { value: "default", label: "项目与本地（缺省）：仓库的 CLAUDE.md 与 .claude/" },
  { value: "user,project,local", label: `全部：再加 ${subject} ~/.claude 的个人设置与 hooks` },
  { value: "", label: "都不读：只用 CrossAgents 注入的项目规则（最可控）" },
];

/** CodeBuddy never reads CLAUDE.md, whichever it loads: the project's rules reach it from the hub. */
const codebuddySourcesFor = (subject: string) => [
  { value: "default", label: "项目与本地（缺省）：仓库里 CodeBuddy 自己的设置" },
  { value: "user,project,local", label: `全部：再加 ${subject} ~/.codebuddy 的个人设置与 hooks` },
  { value: "", label: "都不读：只用 CrossAgents 注入的项目规则（最可控）" },
];

const SOURCES_LABEL = {
  claude: "读取 CLAUDE.md、.claude/ 规则、hooks 与权限",
  codebuddy: "读取 hooks、权限等设置（项目规则总由主机注入）",
};

function settingSourcesOf(agent: Agent): string | null {
  const value = (agent.config as Record<string, unknown> | null)?.setting_sources;
  return typeof value === "string" ? value : null;
}

/** `config.allow_hooks` (SELF.md §B5): off unless someone turned it on for this agent. */
function allowHooksOf(agent: Agent): boolean {
  return (agent.config as Record<string, unknown> | null)?.allow_hooks === true;
}

/**
 * The plugin's models as a list; free text when it lists none or the value is not one of them.
 * Cursor hides its mode in the ID, so its rows show the base model while the value stays the
 * exact variant (`models` already holds one variant per base, the selected one when it is set).
 */
function ModelField({ value, models, plugin, onChange }: { value: string; models: string[]; plugin: string; onChange: (m: string) => void }) {
  const listed = !value || models.includes(value);
  return (
    <Field label="模型" hint="从下一轮起生效">
      {models.length && listed ? (
        <select value={value} onChange={(e) => onChange(e.target.value)}>
          {models.map((m) => (
            <option key={m} value={m}>
              {usesVariantReasoning(plugin) ? prettyModel(cursorMode(m).base) : m}
            </option>
          ))}
          <option value="">插件默认</option>
        </select>
      ) : (
        <input value={value} onChange={(e) => onChange(e.target.value)} placeholder="插件默认" />
      )}
    </Field>
  );
}
