// A work group's team: one row per teammate — vendor and model, reasoning effort, remove —
// shared by the new-work form (TeamDraftEditor, members still to be made) and the work group's
// side (RunSide.tsx, teammates that exist). `who` is what the row starts with: a name, or a
// number while the teammate is only a plan.

import type { ReactNode } from "react";
import type { PluginInfo } from "@bindings/PluginInfo";
import { Icon, VendorMark } from "../../ui";
import { ChipMenu } from "../../ui/Menu";
import { effortLevels, speedKept, speedsOf } from "../../lib/modelSelection";
import { type Member, nextMember, teamConcurrencyTip, teamLine } from "../../lib/team";
import { sameChoice, useModelChoices } from "./modelChoices";
import { ReasoningPicks } from "./reasoningPicks";
import { IconButton } from "../../ui/IconButton";
import styles from "./team.module.css";

/** `member` on another model: the effort stays when the new model has that level, else default. */
function withModel(member: Member, model: string | null, plugins: PluginInfo[]): Member {
  const next = model ?? member.model;
  const plugin = plugins.find((p) => p.name === member.plugin);
  const levels = effortLevels(plugin?.efforts_by_model?.[next] ?? plugin?.efforts);
  return { ...member, model: next, effort: levels.some((l) => l.value === member.effort) ? member.effort : "", speed: speedKept(speedsOf(plugin, next), member.speed) };
}

export function MemberRow({
  plugins,
  value,
  who,
  disabled,
  onChange,
  onRemove,
}: {
  plugins: PluginInfo[] | undefined;
  value: Member;
  who: ReactNode;
  disabled?: boolean;
  onChange: (next: Member) => void;
  onRemove?: () => void;
}) {
  const { modelMenu, chipLabel, choiceLabel, isValidChoice } = useModelChoices(plugins);
  const current = { plugin: value.plugin, model: value.model, ...(value.account ? { account: value.account } : {}) };
  const valid = isValidChoice(current);
  return (
    <div className={styles.row}>
      <div className={styles.head}>
        <div className={styles.who}>{who}</div>
        {onRemove && (
          <IconButton label="移除队员" disabled={disabled} onClick={onRemove}>
            <Icon name="close" size={14} />
          </IconButton>
        )}
      </div>
      <div className={styles.picks} aria-disabled={disabled || undefined}>
        <ChipMenu
          className="chip-model"
          icon={<VendorMark plugin={value.plugin} size={14} />}
          label={chipLabel(current)}
          title={valid ? `${choiceLabel(current)}` : `${choiceLabel(current)}（当前不可用，请重新选择）`}
          items={modelMenu(
            (c) => sameChoice(current, c),
            (c) => onChange(withModel({ ...value, plugin: c.plugin, account: c.account }, c.model, plugins ?? [])),
          )}
          searchable
        />
        <ReasoningPicks
          plugin={plugins?.find((p) => p.name === value.plugin)}
          model={value.model}
          effort={value.effort}
          speed={value.speed}
          onChange={(model, effort) => onChange({ ...value, model: model ?? value.model, effort })}
          onSpeed={(speed) => onChange({ ...value, speed })}
        />
      </div>
    </div>
  );
}

/** "+ 添加队员", and the line that says how many work at once. */
export function TeamFoot({ size, adding, onAdd }: { size: number; adding?: boolean; onAdd: () => void }) {
  return (
    <div className={styles.foot}>
      <button type="button" className="ghost small" disabled={adding} onClick={onAdd}>
        + 添加队员
      </button>
      <span className={styles.line} title={teamConcurrencyTip(size)}>
        {teamLine(size)}
      </span>
    </div>
  );
}

/** The team of a work group still to be started: at least one member. */
export function TeamDraftEditor({
  plugins,
  team,
  fallback,
  onChange,
}: {
  plugins: PluginInfo[] | undefined;
  team: Member[];
  fallback?: Member;
  onChange: (team: Member[]) => void;
}) {
  const { offered, emptyMessage } = useModelChoices(plugins);
  const canAdd = offered.length > 0 && Boolean(team.length > 0 || fallback);
  return (
    <div className={styles.team}>
      {team.map((m, i) => (
        <MemberRow
          key={i}
          plugins={plugins}
          value={m}
          who={`队员 ${i + 1}`}
          onChange={(next) => onChange(team.map((x, j) => (j === i ? next : x)))}
          onRemove={team.length > 1 ? () => onChange(team.filter((_, j) => j !== i)) : undefined}
        />
      ))}
      {plugins !== undefined && offered.length === 0 && emptyMessage && (
        <span className="setting-hint">{emptyMessage}</span>
      )}
      <TeamFoot
        size={team.length}
        adding={!canAdd}
        onAdd={() => {
          if (!canAdd) return;
          const base = team[team.length - 1] ?? fallback;
          if (base) onChange([...team, nextMember(team, base)]);
        }}
      />
    </div>
  );
}
