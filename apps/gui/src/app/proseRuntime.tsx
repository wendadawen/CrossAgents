import { openFile } from "../lib/fileViewer";
import { loadAgentImage } from "../state/agentImage";
import { useResolved } from "../state/fileResolve";
import { registerDefaultProseRuntime } from "../ui/Prose";
import { MediaCard } from "../views/widgets/MediaCard";

/** Connects Prose file links, image loaders, and inline media cards to the host runtime. */
export function installProseRuntime() {
  registerDefaultProseRuntime({
    onOpenFile: openFile,
    loadImage: loadAgentImage,
    useResolve: useResolved,
    renderMedia: ({ kind, alt, path, agent }) => (
      <MediaCard source={{ kind: "agentMedia", agent, path }} mediaKind={kind} label={alt || path} />
    ),
  });
}
