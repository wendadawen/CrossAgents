import type { Agent } from "@bindings/Agent";
import { api, errorText } from "./api";
import { openFile } from "./FileViewer";
import { useResolved } from "./fileResolve";
import { useSharedAgents, useWorks } from "./hub";
import { agentModel } from "./lib/brands";
import { displayName } from "./lib/text";
import { goesByName, workGroupMembers } from "./lib/workGroup";
import { MediaCard } from "./MediaCard";
import { useRunTree } from "./runTree";
import { Avatar as BaseAvatar } from "./ui/Marks";
import { Prose as BaseProse, type ImageLoad, type ProseProps, type ProseRuntime } from "./ui/Prose";

export { InfoTip } from "./InfoTip";
export { agentLine, agentModel, vendorName } from "./lib/brands";
export { relationKind, relationText } from "./lib/relations";
export { agentTone, statusLabel, taskTone, type Tone } from "./lib/status";
export { AVATAR_COLORS, agentName, beyondFirstLine, colorOf, displayName, firstLine, firstSentence, hueOf, isAgent, sessionHref } from "./lib/text";
export { full as time, when as ago } from "./lib/time";
export { Dot, ErrorBox, Field, List, OneLine, SettingLabel, StatusChip, type OneLineTone } from "./ui/Badges";
export { CopyButton, CopyCommand } from "./ui/CopyControls";
export { BrandMark, FamilyMark, Icon, ModelMark, Vendor, VendorMark, type IconName } from "./ui/Marks";
export { AgentImageContext, DiffStat, DocLinksProvider, FileScopeProvider, ImageThumb, useFileScope, type ImageLoad } from "./ui/Prose";

/** All agents, kept fresh by agent events; for showing names instead of ids. */
export function useAgents() {
  return useSharedAgents();
}

let groupCache: { works: unknown; runs: unknown; members: Set<string> } | undefined;

/** Everyone in a work group (lib/workGroup.ts), from the shared works and recent rounds. */
export function useWorkGroupMembers(): Set<string> {
  const works = useWorks().data;
  const runs = useRunTree().data;
  if (!groupCache || groupCache.works !== works || groupCache.runs !== runs) {
    groupCache = { works, runs, members: workGroupMembers(works ?? [], runs ?? []) };
  }
  return groupCache.members;
}

/**
 * What a reply or a status line calls the agent: its name in a work group; in a one-person
 * conversation, which shows no name, the model it runs on.
 */
export function useSpeakerName(agent: Agent): string {
  const named = goesByName(agent, useWorkGroupMembers());
  return named ? displayName(agent) : agentModel(agent);
}

/** Agent avatar connected to work-group membership so solo chats display the vendor mark. */
export function Avatar({ agent, size = 20, status = false }: { agent: Agent; size?: number; status?: boolean }) {
  const showVendor = !agent.profile?.avatar && !goesByName(agent, useWorkGroupMembers());
  return <BaseAvatar agent={agent} size={size} status={status} showVendor={showVendor} />;
}

const agentImages = new Map<string, Promise<ImageLoad>>();

/** An image an agent named by path, as a `data:` URL. A failure is not kept: the file may come later. */
export function loadAgentImage(agent: string, path: string): Promise<ImageLoad> {
  const key = JSON.stringify([agent, path]);
  let pending = agentImages.get(key);
  if (!pending) {
    pending = api.agentImage(agent, path).then(
      (image) => ({ src: `data:${image.mime};base64,${image.data}` }),
      (err: unknown) => {
        agentImages.delete(key);
        return { error: errorText(err) };
      },
    );
    agentImages.set(key, pending);
  }
  return pending;
}

const DEFAULT_PROSE_RUNTIME: ProseRuntime = {
  onOpenFile: openFile,
  loadImage: loadAgentImage,
  useResolve: useResolved,
  renderMedia: ({ kind, alt, path, agent }) => (
    <MediaCard source={{ kind: "agentMedia", agent, path }} mediaKind={kind} label={alt || path} />
  ),
};

export function Prose(props: ProseProps) {
  return <BaseProse {...props} runtime={props.runtime ?? DEFAULT_PROSE_RUNTIME} />;
}
