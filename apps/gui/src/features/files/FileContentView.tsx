import type { ComponentProps } from "react";
import { CodePreview } from "./CodePreview";
import fs from "./Files.module.css";
import type { FileScope, FileState } from "./model";

export function FileContentView({
  scope,
  file,
  line,
  onLine,
  nonce,
  onFollow,
  canOpenExternal,
  copyNoticeVisible,
  source,
  onSource,
  outline,
  onOutline,
  useResolve,
}: {
  scope: FileScope;
  file: FileState;
  line?: number;
  onLine: (n: number | undefined) => void;
  nonce: number;
  onFollow: (path: string, line?: number) => void;
  canOpenExternal: boolean;
  copyNoticeVisible: boolean;
  source?: boolean;
  onSource?: (v: boolean) => void;
  outline?: boolean;
  onOutline?: (v: boolean) => void;
  useResolve?: ComponentProps<typeof CodePreview>["useResolve"];
}) {
  return (
    <>
      {copyNoticeVisible && <div className={fs.fvBanner} role="status">打开的是副本，改动不会写回这台机器</div>}
      <section className={fs.fvCodePane}>
        <CodePreview
          scope={scope}
          file={file}
          line={line}
          onLine={onLine}
          nonce={nonce}
          onFollow={onFollow}
          canOpenExternal={canOpenExternal}
          source={source}
          onSource={onSource}
          outline={outline}
          onOutline={onOutline}
          useResolve={useResolve}
        />
      </section>
    </>
  );
}
