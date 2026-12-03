import { useEffect, useRef, useState } from "react";
import type { Agent } from "@bindings/Agent";
import type { PluginInfo } from "@bindings/PluginInfo";
import type { Work } from "@bindings/Work";
import { Avatar } from "../../ui/Avatar";
import { displayName, sessionHref } from "../../lib/text";
import { PERMISSION_OPTIONS, cursorMcpWarning, permissionOf, type CursorMcpStatus, type PermissionChoice } from "../../lib/permission";
import { nextMember, teamConcurrencyTip, teamLine, type Member } from "../../lib/team";
import { PermissionPicks } from "../../ui/PermissionPicks";
import { MemberRow, TeamFoot } from "../../ui/TeamEditor";
import { memberOf } from "../../state/teamAgents";
import { createEpochTracker } from "./model";
import { RailSection } from "./RailSection";
import styles from "./Session.module.css";
import workStyles from "./WorkSide.module.css";

/**
 * 团队, under 设置: who a work group's tasks go to. Preserves optimistic add/remove/swap state
 * so adding or removing teammates updates immediately without blocking the panel.
 */
export function TeamPanelView({
  workId,
  roundId,
  team,
  worker,
  repo,
  lead,
  agents,
  plugins,
  resetKey,
  onChanged,
  spend,
  onSetModel,
  onCreateTeammate,
  onSetWorkTeam,
  onApplyPermission,
  formatError = (err) => (err instanceof Error ? err.message : String(err)),
}: {
  workId?: string | null;
  roundId?: string;
  team: string[];
  worker?: string;
  repo: string;
  lead?: string;
  agents?: (Agent & { cursor_mcp?: CursorMcpStatus })[];
  plugins?: PluginInfo[];
  resetKey: string;
  onChanged?: () => void;
  spend?: number | null;
  onSetModel: (agentId: string, model: string, effort: string, speed: string) => Promise<Agent>;
  onCreateTeammate: (member: Member, repo: string, like: Agent, picked?: PermissionChoice) => Promise<Agent>;
  onSetWorkTeam: (workId: string, members: string[], worker?: string) => Promise<Work>;
  onApplyPermission: (agent: Agent, choice: PermissionChoice) => Promise<unknown>;
  formatError?: (err: unknown) => string;
}) {
  const [permBusy, setPermBusy] = useState(false);
  const [error, setError] = useState<string>();
  const [confirmedIds, setConfirmedIds] = useState<string[] | null>(null);
  const [localAgents, setLocalAgents] = useState<Record<string, Agent>>({});
  const [pendingAdds, setPendingAdds] = useState<{ tempId: string; member: Member }[]>([]);
  const [pendingRemoves, setPendingRemoves] = useState<string[]>([]);
  const [pendingMembers, setPendingMembers] = useState<Record<string, Member>>({});
  const [busyIds, setBusyIds] = useState<string[]>([]);
  const [picked, setPicked] = useState<PermissionChoice>();

  const teamKey = team.join("\u0000");
  const latestIdsRef = useRef<string[]>(team);
  const queueRef = useRef(Promise.resolve());
  const inFlightOpsRef = useRef(0);
  const epochRef = useRef(createEpochTracker());

  useEffect(() => {
    epochRef.current.bump();
    inFlightOpsRef.current = 0;
    setPermBusy(false);
    setPicked(undefined);
    setConfirmedIds(null);
    setLocalAgents({});
    setPendingAdds([]);
    setPendingRemoves([]);
    setPendingMembers({});
    setBusyIds([]);
    setError(undefined);
    latestIdsRef.current = team;
  }, [resetKey]);

  useEffect(() => {
    if (inFlightOpsRef.current === 0) {
      latestIdsRef.current = team;
      setConfirmedIds(null);
    }
  }, [teamKey]);

  if (!workId || !agents) return null;

  const findAgent = (id: string) => localAgents[id] ?? agents.find((a) => a.id === id);
  const baseIds = confirmedIds ?? team;
  const visibleIds = baseIds.filter((id) => !pendingRemoves.includes(id));
  const members = visibleIds.map(findAgent).filter((a): a is Agent => !!a);
  const like = members[members.length - 1] ?? findAgent(lead ?? "");
  if (!like) return null;

  const enqueueTeam = (opEpoch: number, work: () => Promise<void>) => {
    inFlightOpsRef.current++;
    const next = queueRef.current
      .then(
        () => (epochRef.current.isCurrent(opEpoch) ? work() : undefined),
        () => (epochRef.current.isCurrent(opEpoch) ? work() : undefined),
      )
      .finally(() => {
        if (epochRef.current.isCurrent(opEpoch)) {
          inFlightOpsRef.current = Math.max(0, inFlightOpsRef.current - 1);
        }
      });
    queueRef.current = next;
    return next;
  };

  const setTeam = (ids: string[], swap?: { from: string; to: string }) => {
    const nextWorker = swap && worker === swap.from ? swap.to : worker && ids.includes(worker) ? worker : ids[0];
    return onSetWorkTeam(workId, ids, nextWorker);
  };

  const change = (agent: Agent, next: Member) => {
    const opEpoch = epochRef.current.current();
    setError(undefined);
    setPendingMembers((prev) => ({ ...prev, [agent.id]: next }));
    setBusyIds((prev) => (prev.includes(agent.id) ? prev : [...prev, agent.id]));
    const was = memberOf(agent);
    if (next.plugin === was.plugin && (next.account ?? "") === (was.account ?? "")) {
      void onSetModel(agent.id, next.model, next.effort, next.speed ?? "")
        .then((updated) => {
          if (!epochRef.current.isCurrent(opEpoch)) return;
          setLocalAgents((prev) => ({ ...prev, [updated.id]: updated }));
          onChanged?.();
        })
        .catch((err) => {
          if (!epochRef.current.isCurrent(opEpoch)) return;
          setError(formatError(err));
        })
        .finally(() => {
          if (!epochRef.current.isCurrent(opEpoch)) return;
          setPendingMembers((prev) => {
            const copy = { ...prev };
            delete copy[agent.id];
            return copy;
          });
          setBusyIds((prev) => prev.filter((id) => id !== agent.id));
        });
      return;
    }
    const createPromise = onCreateTeammate(next, repo, agent, picked);
    void enqueueTeam(opEpoch, async () => {
      try {
        const made = await createPromise;
        if (!epochRef.current.isCurrent(opEpoch)) return;
        setLocalAgents((prev) => ({ ...prev, [made.id]: made }));
        const nextIds = latestIdsRef.current.map((id) => (id === agent.id ? made.id : id));
        latestIdsRef.current = nextIds;
        const updatedWork = await setTeam(nextIds, { from: agent.id, to: made.id });
        if (!epochRef.current.isCurrent(opEpoch)) return;
        setConfirmedIds(updatedWork.team);
        onChanged?.();
      } catch (err) {
        if (!epochRef.current.isCurrent(opEpoch)) return;
        setError(formatError(err));
      } finally {
        if (epochRef.current.isCurrent(opEpoch)) {
          setPendingMembers((prev) => {
            const copy = { ...prev };
            delete copy[agent.id];
            return copy;
          });
          setBusyIds((prev) => prev.filter((id) => id !== agent.id));
        }
      }
    });
  };

  const add = () => {
    const opEpoch = epochRef.current.current();
    setError(undefined);
    const currentMembers = [...members.map(memberOf), ...pendingAdds.map((p) => p.member)];
    const memberSpec = nextMember(currentMembers, memberOf(like));
    const tempId = `pending-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
    setPendingAdds((prev) => [...prev, { tempId, member: memberSpec }]);
    const createPromise = onCreateTeammate(memberSpec, repo, like, picked);
    void enqueueTeam(opEpoch, async () => {
      try {
        const made = await createPromise;
        if (!epochRef.current.isCurrent(opEpoch)) return;
        setLocalAgents((prev) => ({ ...prev, [made.id]: made }));
        const nextIds = latestIdsRef.current.includes(made.id) ? latestIdsRef.current : [...latestIdsRef.current, made.id];
        latestIdsRef.current = nextIds;
        const updatedWork = await setTeam(nextIds);
        if (!epochRef.current.isCurrent(opEpoch)) return;
        setConfirmedIds(updatedWork.team);
        onChanged?.();
      } catch (err) {
        if (!epochRef.current.isCurrent(opEpoch)) return;
        setError(formatError(err));
      } finally {
        if (epochRef.current.isCurrent(opEpoch)) {
          setPendingAdds((prev) => prev.filter((p) => p.tempId !== tempId));
        }
      }
    });
  };

  const remove = (agent: Agent) => {
    const opEpoch = epochRef.current.current();
    setError(undefined);
    setPendingRemoves((prev) => (prev.includes(agent.id) ? prev : [...prev, agent.id]));
    void enqueueTeam(opEpoch, async () => {
      const prevIds = latestIdsRef.current;
      const nextIds = prevIds.filter((id) => id !== agent.id);
      latestIdsRef.current = nextIds;
      try {
        const updatedWork = await setTeam(nextIds);
        if (!epochRef.current.isCurrent(opEpoch)) return;
        setConfirmedIds(updatedWork.team);
        onChanged?.();
      } catch (err) {
        if (!epochRef.current.isCurrent(opEpoch)) return;
        latestIdsRef.current = prevIds;
        setError(formatError(err));
      } finally {
        if (epochRef.current.isCurrent(opEpoch)) {
          setPendingRemoves((prev) => prev.filter((id) => id !== agent.id));
        }
      }
    });
  };

  const perms = members.map(permissionOf);
  const pending = picked !== undefined && !error && (permBusy || perms.some((p) => p !== picked));
  const mixed = !pending && new Set(perms).size > 1;
  const permWord = (p: PermissionChoice) => PERMISSION_OPTIONS.find((o) => o.value === p)?.short ?? "";
  const shown: PermissionChoice | "mixed" = pending ? picked : mixed ? "mixed" : (perms[0] ?? null);
  const cursorMembers = members.filter((agent) =>
    (agent.driver ?? plugins?.find((plugin) => plugin.name === agent.plugin)?.driver ?? (agent.plugin === "cursor" ? "cursor-native" : undefined)) === "cursor-native",
  );
  const cursorWarning = cursorMembers.map((agent) =>
    cursorMcpWarning(agents.find((entry) => entry.id === agent.id)?.cursor_mcp, pending ? picked : undefined),
  ).find(Boolean);
  const setPermission = (p: PermissionChoice) => {
    const opEpoch = epochRef.current.current();
    setPicked(p);
    setPermBusy(true);
    setError(undefined);
    void Promise.all(members.map((a) => onApplyPermission(a, p)))
      .then(() => {
        if (!epochRef.current.isCurrent(opEpoch)) return;
        onChanged?.();
      })
      .catch((err) => {
        if (!epochRef.current.isCurrent(opEpoch)) return;
        setError(formatError(err));
      })
      .finally(() => {
        if (!epochRef.current.isCurrent(opEpoch)) return;
        setPermBusy(false);
      });
  };
  const permTitle = `${mixed ? `不一致：${members.map((a, i) => `${displayName(a)} ${permWord(perms[i])}`).join("，")}。` : ""}空闲的队员下次启动生效，忙的做完这次再生效；之后加的队员也用它`;

  const memberCount = members.length + pendingAdds.length;

  return (
    <div className={styles.inspectorRail}>
      <RailSection
        id="team-members"
        title="团队成员"
        aside={<span title={teamConcurrencyTip(memberCount)}>{teamLine(memberCount)}</span>}
        defaultOpen
      >
        <div className={styles.teamBody}>
          {members.length > 0 && (
            <div className={workStyles.workSetRow} title={permTitle}>
              <span>
                权限{mixed && <span className="dim"> · 不一致</span>}
              </span>
              <PermissionPicks
                variant="compact"
                label="权限"
                value={shown}
                onChange={setPermission}
                disabled={permBusy}
                cursorNative={cursorMembers.length > 0}
                cursorWarning={cursorWarning}
              />
            </div>
          )}
          {members.map((a) => (
            <MemberRow
              key={a.id}
              plugins={plugins}
              value={pendingMembers[a.id] ?? memberOf(a)}
              who={
                <a className={styles.member} href={sessionHref(a, roundId)} title={`打开 ${displayName(a)} 的对话`}>
                  <Avatar agent={a} size={18} />
                  <span className="truncate">{displayName(a)}</span>
                </a>
              }
              disabled={busyIds.includes(a.id)}
              onChange={(next) => change(a, next)}
              onRemove={members.length > 1 ? () => remove(a) : undefined}
            />
          ))}
          {pendingAdds.map((p) => (
            <MemberRow
              key={p.tempId}
              plugins={plugins}
              value={p.member}
              who={
                <span className={styles.member} title="正在加入团队…">
                  <span className="truncate muted">添加中…</span>
                </span>
              }
              disabled
              onChange={() => {}}
            />
          ))}
          <TeamFoot size={members.length + pendingAdds.length} onAdd={add} />
          {spend != null && (
            <div className={workStyles.workSetRow} title="这个对话和团队一共花了多少（各自报告的费用之和）">
              <span>对话花费</span>
              <span>${spend.toFixed(2)}</span>
            </div>
          )}
          {error && (
            <p className={workStyles.workFootErr} role="alert" title={error}>
              {error}
            </p>
          )}
        </div>
      </RailSection>
    </div>
  );
}
