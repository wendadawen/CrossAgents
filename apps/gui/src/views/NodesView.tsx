import { useState, type FormEvent } from "react";
import { Activity, BookOpen, FolderOpen, GitBranch, Lightbulb, Plug } from "lucide-react";
import type { RemoteNodeInfo } from "@bindings/RemoteNodeInfo";
import { ApiError, api, errorText } from "../api";
import { ErrorBox } from "../components";
import { useHubInfo } from "../hub";
import type { FeatureSupport } from "../lib/features";
import { normalizeNodeOs, selectNode, useNodes } from "../nodes";
import { OsIcon } from "../osIcon";
import { RemoteDirPicker } from "../RemoteDirPicker";
import { navigate } from "../router";
import { selectWorkspace } from "../workspace";

function InlineRenameForm({
  initial,
  placeholder,
  allowEmpty = false,
  onSave,
  onCancel,
}: {
  initial: string;
  placeholder: string;
  allowEmpty?: boolean;
  onSave: (next: string) => Promise<void>;
  onCancel: () => void;
}) {
  const [value, setValue] = useState(initial);
  const [busy, setBusy] = useState(false);

  async function submit(e: FormEvent) {
    e.preventDefault();
    if (busy) return;
    const trimmed = value.trim();
    if (!allowEmpty && !trimmed) return;
    setBusy(true);
    try {
      await onSave(trimmed);
    } finally {
      setBusy(false);
    }
  }

  return (
    <form className="inline-rename" onSubmit={submit}>
      <input
        value={value}
        onChange={(e) => setValue(e.target.value)}
        placeholder={placeholder}
        maxLength={64}
        autoFocus
      />
      <button type="submit" className="primary small" disabled={busy || (!allowEmpty && !value.trim())}>
        保存
      </button>
      <button type="button" className="ghost small" disabled={busy} onClick={onCancel}>
        取消
      </button>
    </form>
  );
}

export function NodesView({
  git,
  lessons,
}: {
  git: FeatureSupport;
  lessons: FeatureSupport;
}) {
  const hubInfo = useHubInfo();
  const nodes = useNodes();
  const [error, setError] = useState<string>();
  const [editingHub, setEditingHub] = useState(false);
  const [editingNodeId, setEditingNodeId] = useState<string | null>(null);
  const [pickerTarget, setPickerTarget] = useState<{
    node: string;
    label: string;
    os?: string;
    initialPath?: string;
  } | null>(null);

  const hub = hubInfo.data;
  const hubName = hub?.machine?.hostname || "中心电脑";
  const remoteNodes: RemoteNodeInfo[] = (nodes.data ?? []).filter((n) => !n.local);

  async function saveHubName(next: string) {
    setError(undefined);
    try {
      await api.setHubName(next);
      hubInfo.reload();
      nodes.reload();
      setEditingHub(false);
    } catch (err) {
      setError(err instanceof ApiError && err.status === 403 ? err.message : errorText(err));
    }
  }

  async function saveNodeName(id: string, next: string) {
    setError(undefined);
    try {
      await api.renameDevice(id, next);
      nodes.reload();
      setEditingNodeId(null);
    } catch (err) {
      setError(err instanceof ApiError && err.status === 403 ? err.message : errorText(err));
    }
  }

  const tools = [
    { href: "#/usage", label: "用量与额度", icon: <Activity size={15} />, disabled: false },
    {
      href: "#/git",
      label: "Git 仓库",
      icon: <GitBranch size={15} />,
      disabled: git.known && (!git.show || git.disabled),
    },
    { href: "#/expertise", label: "个人偏好", icon: <Lightbulb size={15} />, disabled: false },
    {
      href: "#/lessons",
      label: "排障经验",
      icon: <BookOpen size={15} />,
      disabled: lessons.known && (!lessons.show || lessons.disabled),
    },
    { href: "#/extensions", label: "扩展", icon: <Plug size={15} />, disabled: false },
  ];

  return (
    <div className="ca-detail-main">
      <div className="ca-root-head">
        <h2>节点与目录</h2>
        <a className="ghost small button" href="#/settings/connection">
          接入新节点
        </a>
      </div>

      <div className="ca-root-scroll">
        <div className="ca-root-inner">
          <ErrorBox error={error || nodes.error || hubInfo.error} />

          <div className="ca-nodes-grid">
            {/* Local Hub Card */}
            <article className="ca-node-card">
              <div className="ca-node-top">
                <div className="ca-todo-agent">
                  <OsIcon os={normalizeNodeOs(hub?.machine?.os)} size={16} />
                  <span className="truncate">{hubName}</span>
                </div>
                <span className="chip small ok">中心</span>
              </div>

              {editingHub ? (
                <InlineRenameForm
                  initial={hub?.machine?.hostname ?? ""}
                  placeholder="输入中心显示名"
                  allowEmpty
                  onSave={saveHubName}
                  onCancel={() => setEditingHub(false)}
                />
              ) : (
                <>
                  <div className="ca-node-path mono">
                    {hub?.machine?.os || "macos"} · v{hub?.version || "…"}
                  </div>
                  {hub?.home && <div className="ca-node-path mono">{hub.home}</div>}
                  <div className="ca-node-actions">
                    <button
                      type="button"
                      className="ghost small"
                      onClick={() => setEditingHub(true)}
                    >
                      改名
                    </button>
                    <button
                      type="button"
                      className="primary small"
                      onClick={() =>
                        setPickerTarget({
                          node: "local",
                          label: hubName,
                          os: hub?.machine?.os,
                        })
                      }
                    >
                      <FolderOpen size={13} />
                      浏览目录
                    </button>
                  </div>
                </>
              )}
            </article>

            {/* Remote Nodes */}
            {remoteNodes.map((node) => (
              <article key={node.id} className={`ca-node-card ${node.online ? "" : "offline"}`}>
                <div className="ca-node-top">
                  <div className="ca-todo-agent">
                    <OsIcon os={normalizeNodeOs(node.os)} size={16} />
                    <span className="truncate">{node.name}</span>
                  </div>
                  <span className={`chip small ${node.online ? "ok" : ""}`}>
                    {node.online ? "在线" : "离线"}
                  </span>
                </div>

                {editingNodeId === node.id ? (
                  <InlineRenameForm
                    initial={node.name}
                    placeholder="输入节点名称"
                    onSave={(next) => saveNodeName(node.id, next)}
                    onCancel={() => setEditingNodeId(null)}
                  />
                ) : (
                  <>
                    <div className="ca-node-path mono">
                      {node.os} · {node.arch} · v{node.version}
                    </div>
                    <div className="ca-node-path mono">{node.default_cwd || node.hostname}</div>
                    <div className="ca-node-actions">
                      <button
                        type="button"
                        className="ghost small"
                        onClick={() => setEditingNodeId(node.id)}
                      >
                        改名
                      </button>
                      <button
                        type="button"
                        className="primary small"
                        disabled={!node.online}
                        onClick={() =>
                          setPickerTarget({
                            node: node.id,
                            label: node.name,
                            os: node.os,
                            initialPath: node.default_cwd,
                          })
                        }
                      >
                        <FolderOpen size={13} />
                        浏览目录
                      </button>
                    </div>
                  </>
                )}
              </article>
            ))}
          </div>

          <section className="ca-tools-strip">
            <h3>常用工具</h3>
            <div className="ca-tools-links">
              {tools.map((t) => (
                <a
                  key={t.href}
                  href={t.href}
                  className={`ca-tool-link ${t.disabled ? "off" : ""}`}
                >
                  {t.icon}
                  <span>{t.label}</span>
                </a>
              ))}
            </div>
          </section>
        </div>
      </div>

      {pickerTarget && (
        <RemoteDirPicker
          node={pickerTarget.node}
          label={pickerTarget.label}
          os={pickerTarget.os}
          initialPath={pickerTarget.initialPath}
          onClose={() => setPickerTarget(null)}
          onSelect={(chosenPath) => {
            const nodeId = pickerTarget.node;
            setPickerTarget(null);
            selectNode(nodeId === "local" ? "" : nodeId);
            selectWorkspace(chosenPath);
            navigate("new");
          }}
        />
      )}
    </div>
  );
}
