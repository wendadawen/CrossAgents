// Program chooser for opening a workspace file in default app, detected editors (with line jump),
// system file manager, or a custom application picker.
import { useEffect, useMemo, useRef, useState } from "react";
import { ChevronDown, ExternalLink } from "lucide-react";
import { Menu, type MenuItem } from "../../ui/Menu";
import { createRetryingLoader } from "./helpers";

type OpenApp = { id: string; label: string };

const LAST_APP_KEY = "crossagents.openWithApp";
const FALLBACK_APPS: OpenApp[] = [{ id: "default", label: "默认程序" }];

let appsLoader: ReturnType<typeof createRetryingLoader<OpenApp[]>> | null = null;

function getAppsLoader() {
  if (!appsLoader) {
    appsLoader = createRetryingLoader(
      () => {
        const fetcher = window.crossagents?.listOpenApps;
        return fetcher ? fetcher() : Promise.resolve(FALLBACK_APPS);
      },
      (apps) => (apps.length ? apps : FALLBACK_APPS),
    );
  }
  return appsLoader;
}

function loadOpenApps(): Promise<OpenApp[]> {
  if (!window.crossagents?.listOpenApps) return Promise.resolve(FALLBACK_APPS);
  return getAppsLoader().load(FALLBACK_APPS);
}

function readLastApp(): string {
  try {
    return localStorage.getItem(LAST_APP_KEY) ?? "";
  } catch {
    return "";
  }
}

function rememberApp(id: string) {
  if (id === "choose" || id === "reveal") return;
  try {
    localStorage.setItem(LAST_APP_KEY, id);
  } catch {
    // Ignore storage failures.
  }
}

export function OpenWithMenu({
  disabled,
  compact = false,
  onOpen,
}: {
  disabled?: boolean;
  compact?: boolean;
  onOpen: (appId: string) => void;
}) {
  const [open, setOpen] = useState(false);
  const [apps, setApps] = useState<OpenApp[]>(() => appsLoader?.getCached() ?? FALLBACK_APPS);
  const [lastApp, setLastApp] = useState<string>(() => readLastApp());
  const anchorRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (!open || appsLoader?.getCached()) return;
    let active = true;
    void loadOpenApps().then((list) => {
      if (active) setApps(list);
    });
    return () => {
      active = false;
    };
  }, [open]);

  const items = useMemo<MenuItem[]>(() => {
    const primary = apps.filter((a) => a.id !== "reveal" && a.id !== "choose");
    const extra = apps.filter((a) => a.id === "reveal" || a.id === "choose");
    const pick = (id: string) => {
      rememberApp(id);
      if (id !== "choose" && id !== "reveal") setLastApp(id);
      onOpen(id);
    };
    const out: MenuItem[] = primary.map((app) => ({
      label: app.id === lastApp ? `${app.label}（上次）` : app.label,
      onSelect: () => pick(app.id),
    }));
    if (out.length && extra.length) out.push({ kind: "separator" });
    for (const app of extra) {
      out.push({ label: app.label, onSelect: () => pick(app.id) });
    }
    return out;
  }, [apps, lastApp, onOpen]);

  return (
    <>
      <button
        ref={anchorRef}
        type="button"
        className={compact ? "ghost icon" : "ghost small"}
        disabled={disabled}
        aria-haspopup="menu"
        aria-expanded={open}
        title="选择程序打开这个文件"
        aria-label="打开方式"
        onClick={() => setOpen((v) => !v)}
      >
        <ExternalLink size={compact ? 13 : 14} />
        {!compact && (
          <>
            打开方式
            <ChevronDown size={13} aria-hidden="true" />
          </>
        )}
      </button>
      {open && <Menu anchorRef={anchorRef} items={items} onClose={() => setOpen(false)} align="end" />}
    </>
  );
}
