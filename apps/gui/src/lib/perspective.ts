export type HubPerspective = {
  remote: boolean;
  hubName?: string;
};

/** Subject name for the active Hub ("本机" on desktop local mode, Hub machine name on remote clients). */
export function hubSubject(p: HubPerspective): string {
  if (!p.remote) return "本机";
  const name = p.hubName?.trim();
  return name || "主机";
}

export function cliSectionTitle(p: HubPerspective): string {
  return p.remote ? `${hubSubject(p)} 的 CLI` : "本机的 CLI";
}

export function egressScanTitle(p: HubPerspective): string {
  return p.remote
    ? `重新扫描 ${hubSubject(p)} 代理端口并探测各出口的真实 IP 与国家/地区`
    : "重新扫描本机代理端口并探测各出口的真实 IP 与国家/地区";
}

export function projectDirPlaceholder(p: HubPerspective): string {
  return p.remote
    ? `${hubSubject(p)} 上的目录（会把该目录改绑到这个项目）`
    : "本机目录（会把该目录改绑到这个项目）";
}

/**
 * Rewrites legacy local-centric account labels ("本机 Claude 登录", "本机的 Antigravity")
 * cleanly for both remote and local perspectives while preserving user-chosen labels.
 */
export function formatAccountLabel(
  rawLabel: string | null | undefined,
  id: string,
  p: HubPerspective,
): string {
  const label = rawLabel?.trim();
  if (!label) return id;
  // The one account of Antigravity, Cursor and CodeBuddy: on a phone, the hub's login.
  if (label === "本机登录") return p.remote ? `${hubSubject(p)} 的登录` : label;
  if (label === "本机" || label === "本机的") {
    return p.remote ? hubSubject(p) : "本机";
  }
  const legacy = /^本机(?:的)?\s*(.+?)(?:\s*登录)?$/.exec(label);
  if (legacy) {
    const inner = legacy[1].trim();
    if (!inner) return p.remote ? hubSubject(p) : label;
    return p.remote ? `${inner}（${hubSubject(p)}）` : `${inner}（本机）`;
  }
  return label;
}

/**
 * Clarifies egress option labels from the current perspective so "本机 :7890" and "无代理"
 * unambiguously refer to the Hub computer rather than the phone.
 */
export function formatEgressLabel(
  rawLabel: string,
  source: string | undefined,
  p: HubPerspective,
): string {
  const label = rawLabel.trim();
  const subject = hubSubject(p);

  if (source === "direct" || /^(?:直连|无代理)(?:\s*\(Direct\))?$/i.test(label)) {
    return p.remote ? `${subject} 无代理` : "无代理";
  }

  if (!p.remote) return label;

  const portMatch = /^本机(?:的)?\s*[:：]\s*(.+)$/.exec(label);
  if (portMatch) return `${subject} :${portMatch[1].trim()}`;

  const localPrefix = /^本机(?:的)?\s*(.+)$/.exec(label);
  if (localPrefix) return `${subject} ${localPrefix[1].trim()}`;

  if (label === "本机" || label === "本机的") return `${subject} 代理`;

  const sysWithUrl = /^系统代理\s*\((.+)\)$/.exec(label);
  if (sysWithUrl) return `${subject} 系统代理 (${sysWithUrl[1].trim()})`;
  if (label === "系统代理") return `${subject} 系统代理`;

  if (source === "env" && label.startsWith("环境变量")) {
    return `${subject} ${label}`;
  }

  return label;
}
