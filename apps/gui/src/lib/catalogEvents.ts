export function catalogEvent(type: string): "reset" | "refresh" | undefined {
  if (["account.created", "account.removed", "account.login_finished", "plugin.changed"].includes(type)) return "reset";
  if (
    type.startsWith("account.") ||
    type === "network.changed" ||
    type === "cli.install.started" ||
    type === "cli.install.finished"
  ) {
    return "refresh";
  }
  return undefined;
}
