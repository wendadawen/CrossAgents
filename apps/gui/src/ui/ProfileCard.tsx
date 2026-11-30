import type { Agent } from "@bindings/Agent";
import { Avatar, Icon, vendorName } from "../components";
import { prettyModel } from "../lib/models";
import styles from "./ProfileCard.module.css";

/**
 * 名片 at a glance, like a title's hover card: the face and name, then one line each for the
 * model, the vendor and the directory. 编辑 opens the form in its place.
 */
/** `dir`: where it works (its project, or its own directory). */
export function ProfileCard({ agent, dir, onEdit, onClose }: { agent: Agent; dir?: string; onEdit: () => void; onClose: () => void }) {
  const rows: { key: string; label: string; value: string; mono?: boolean; tip?: string }[] = [
    { key: "model", label: "模型", value: agent.model ? prettyModel(agent.model) : "插件默认", tip: agent.model ?? undefined },
    { key: "vendor", label: "厂商", value: [vendorName(agent.plugin), agent.driver].filter(Boolean).join(" · ") },
    ...(dir ? [{ key: "dir", label: "目录", value: dir, mono: true, tip: dir }] : []),
  ];
  return (
    <div className={styles.card}>
      <div className={styles.head}>
        <Avatar agent={agent} size={36} />
        <div className={styles.who}>
          <span className={styles.name}>{agent.name}</span>
          {agent.profile.title && <span className={styles.note}>{agent.profile.title}</span>}
        </div>
        <button type="button" className="ghost small" onClick={onEdit} title="名字、头像、人设、模型和权限">
          编辑
        </button>
        <button type="button" className="v3-ib sm" onClick={onClose} title="关闭" aria-label="关闭">
          <Icon name="close" size={14} />
        </button>
      </div>
      <dl className={styles.rows}>
        {rows.map((r) => (
          <div key={r.key} className={styles.row}>
            <dt>{r.label}</dt>
            <dd className={r.mono ? styles.mono : undefined} title={r.tip}>
              {r.value}
            </dd>
          </div>
        ))}
      </dl>
      {agent.profile.persona?.trim() && (
        <p className={styles.persona} title={agent.profile.persona}>
          {agent.profile.persona}
        </p>
      )}
    </div>
  );
}
