// The `/` menu's rows, each listed once: a driver may report the same command twice, and two rows
// with one React key make the list grow on every filter. Pure, so it is tested (slashDedupe.test.ts).

/**
 * Keeps the first command for each key, across all groups in order. A group keeps its place and
 * its label even when its commands are all dropped; the input is not changed.
 */
export function dedupeGroups<G extends { commands: { key: string }[] }>(groups: G[]): G[] {
  const seen = new Set<string>();
  return groups.map((g) => ({
    ...g,
    commands: g.commands.filter((c) => {
      if (seen.has(c.key)) return false;
      seen.add(c.key);
      return true;
    }),
  }));
}
