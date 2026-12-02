import { api, errorText } from "../api";
import type { ImageLoad } from "../ui/Prose";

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
