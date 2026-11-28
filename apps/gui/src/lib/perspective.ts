export type HubPerspective = {
  remote: boolean;
  hubName?: string;
};

/** Subject name for the active Hub ("本机" on desktop local mode, Hub machine name on remote clients). */
export function hubSubject(p: HubPerspective): string {
  if (!p.remote) return "本机";
  const name = p.hubName?.trim();
  return name || "中心";
}

export function cliSectionTitle(p: HubPerspective): string {
  return p.remote ? `${hubSubject(p)} 的 CLI` : "本机的 CLI";
}

export function autoDiscoverHint(p: HubPerspective): string {
  return p.remote
    ? `暂无账号，可手动添加；${hubSubject(p)}已登录的 CLI 会自动识别。`
    : "暂无账号，可手动添加；本机已登录 CLI 会自动识别。";
}

export function scanLoginHint(p: HubPerspective): string {
  return p.remote
    ? `正在查找 ${hubSubject(p)} 上的 Codex 与 Claude 登录…`
    : "正在查找本机的 Codex 与 Claude 登录…";
}

export function missingLoginHint(provider: string, p: HubPerspective): string {
  return p.remote
    ? `${hubSubject(p)} 上没有找到 ${provider} 的登录。可以导入 ${hubSubject(p)} 上的 Codex（~/.codex/auth.json）与 Claude（~/.claude/.credentials.json）登录。`
    : `本机没有找到 ${provider} 的登录。可以导入 Codex（~/.codex/auth.json）与 Claude（~/.claude/.credentials.json）的登录。`;
}

export function localLoginOptionLabel(p: HubPerspective): string {
  return p.remote
    ? `使用 ${hubSubject(p)} 已有的登录（与中心共用）`
    : "使用本机已有的登录（与本机共用）";
}

export function copyLoginOptionLabel(p: HubPerspective): string {
  return p.remote
    ? `从 ${hubSubject(p)} 登录复制一份到独立目录`
    : "从本机登录复制一份到独立目录";
}

export function sharedKeychainHint(p: HubPerspective): string {
  return p.remote
    ? `与 ${hubSubject(p)} CLI 共用系统钥匙串，重新登录会同步切换该账号。`
    : "与本机 CLI 共用系统钥匙串，重新登录会同步切换本机账号。";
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
 * Clarifies egress option labels from the current perspective so "本机 :7890" and "直连"
 * unambiguously refer to the Hub computer rather than the phone.
 */
export function formatEgressLabel(
  rawLabel: string,
  source: string | undefined,
  p: HubPerspective,
): string {
  const label = rawLabel.trim();
  const subject = hubSubject(p);

  if (source === "direct" || /^直连(?:\s*\(Direct\))?$/i.test(label)) {
    return p.remote ? `${subject} 直连` : "直连";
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
