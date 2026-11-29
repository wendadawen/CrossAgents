/**
 * A hub note with its network addresses taken out. The note for an API override names the
 * endpoint it goes to (`ANTHROPIC_BASE_URL（http://127.0.0.1:15721）`); 设置 shows what kind of
 * route it is, never the address of a relay or a proxy.
 */
export function withoutAddresses(note: string): string {
  return note
    .replace(/[（(]\s*[a-z][a-z0-9+.-]*:\/\/[^）)]*[）)]/gi, "")
    .replace(/\b[a-z][a-z0-9+.-]*:\/\/[^\s，。；、）)]+/gi, "")
    .replace(/\b(?:\d{1,3}\.){3}\d{1,3}(?::\d+)?\b/g, "")
    .replace(/\blocalhost(?::\d+)?\b/gi, "")
    .replace(/\s{2,}/g, " ")
    .trim();
}
