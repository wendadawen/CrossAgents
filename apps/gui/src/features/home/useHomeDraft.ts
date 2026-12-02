import { useEffect, useRef, useState } from "react";
import { useHeld } from "../../views/widgets/attach";
import * as draft from "../../lib/draft";
import { t } from "../../lib/i18n";
import { deliverInitialChat, restoreDraftHeld } from "./draftHelpers";

const DRAFT: draft.Where = { kind: "home" };

export function useHomeDraft(onError: (msg: string | undefined) => void) {
  const kept = useRef(draft.read(DRAFT));
  const [request, setRequest] = useState(kept.current?.text ?? "");
  const [draftNote, setDraftNote] = useState<string>();
  const files = useHeld(onError);

  useEffect(() => {
    restoreDraftHeld(kept.current, files.restore);
  }, []);

  useEffect(() => {
    const timer = setTimeout(() => {
      const out = draft.write(DRAFT, { text: request, title: "", held: files.held });
      setDraftNote(
        !out.kept && files.held.length
          ? t("draft.notKept")
          : out.dropped
            ? t("draft.filesTooBig", { n: out.dropped })
            : undefined,
      );
    }, 400);
    return () => clearTimeout(timer);
  }, [request, files.held]);

  const clearDraft = () => {
    kept.current = undefined;
    draft.forget(DRAFT);
    setDraftNote(undefined);
    files.clear();
  };

  const uploads = () => files.held.map(({ name, mime, data }) => ({ name, mime, data }));

  return { request, setRequest, draftNote, files, clearDraft, uploads, deliverInitialChat };
}
