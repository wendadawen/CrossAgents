import { memo } from "react";
import { loadAgentImage } from "../../state/agentImage";
import { openFile } from "../../lib/fileViewer";
import { useResolved } from "../../state/fileResolve";
import { MediaCard } from "./MediaCard";
import { Prose as BaseProse, type ProseProps, type ProseRuntime } from "../../ui/Prose";

export { loadAgentImage } from "../../state/agentImage";
export { AgentImageContext, DiffStat, FileScopeProvider, ImageThumb, useFileScope, type ImageLoad } from "../../ui/Prose";

const DEFAULT_PROSE_RUNTIME: ProseRuntime = {
  onOpenFile: openFile,
  loadImage: loadAgentImage,
  useResolve: useResolved,
  renderMedia: ({ kind, alt, path, agent }) => (
    <MediaCard source={{ kind: "agentMedia", agent, path }} mediaKind={kind} label={alt || path} />
  ),
};

export const Prose = memo(function Prose(props: ProseProps) {
  return <BaseProse {...props} runtime={props.runtime ?? DEFAULT_PROSE_RUNTIME} />;
});
