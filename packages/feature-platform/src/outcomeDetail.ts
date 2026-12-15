/**
 * An update outcome's detail, as the update agent writes it (gap 8 of the
 * update tests): its cause, then, after a blank line, the failing
 * containers' last lines, one block each ("Last lines of NAME (state)
 * [on MACHINE]:" and its lines), already bounded and masked by the agent.
 */
export function splitDetail(detail: string): { cause: string; lines: string } {
  const at = detail.indexOf("\n\n");
  if (at < 0) return { cause: detail, lines: "" };
  return { cause: detail.slice(0, at).trim(), lines: detail.slice(at + 2).trim() };
}

/** A translator: a key of `platform:updates.outcome.*` and its values. */
export type Translate = (key: string, values: Record<string, string>) => string;

/**
 * The agent's known sentences (quality-sdk `updater::engine`), in the order
 * they are tried: the key under `platform:updates.outcome.` and the values
 * the match gives. `reason` values are themselves translated when they are a
 * known sentence; every other value (versions, paths, the agent's free-form
 * causes) is kept as it came.
 */
const SENTENCES: { re: RegExp; key: string; names: string[] }[] = [
  {
    re: /^updated from (\S+) to (\S+?)(?:\. (.*))?$/s,
    key: "updated",
    names: ["from", "to", "rest"],
  },
  {
    re: /^work was still running after (\d+) min: it is tried later$/,
    key: "postponed",
    names: ["minutes"],
  },
  { re: /^not updated: the backup failed \((.*)\)$/s, key: "backupFailed", names: ["error"] },
  { re: /^not updated: no room for a role backup: (.*)$/s, key: "noRoom", names: ["why"] },
  { re: /^not updated: (.*)$/s, key: "notUpdated", names: ["why"] },
  { re: /^could not prepare: (.*)$/s, key: "notPrepared", names: ["error"] },
  {
    re: /^the release's agent (\S+) did not take over: (.*); the previous agent runs, nothing was changed$/s,
    key: "agentNotTakenOver",
    names: ["agent", "why"],
  },
  {
    re: /^(.*); restoring the backup did not work either \((.*)\)\. Backup: (.*)$/s,
    key: "critical",
    names: ["reason", "error", "backup"],
  },
  {
    re: /^(.*)\. The backup taken before updating \((.*)\) was restored and (\S+) is back\.$/s,
    key: "restored",
    names: ["reason", "backup", "version"],
  },
  {
    re: /^(.*)\. It went back to (\S+?) on the same database; nothing was lost\.(?: (.*))?$/s,
    key: "rolledBack",
    names: ["reason", "version", "rest"],
  },
  {
    re: /^(.*)\. It went back to (\S+?)\. (.*)$/s,
    key: "rolledBackNote",
    names: ["reason", "version", "rest"],
  },
  {
    re: /^(.*); the previous one did not answer either \((.*)\)$/s,
    key: "previousSilent",
    names: ["reason", "error"],
  },
  { re: /^could not apply: (.*)$/s, key: "notApplied", names: ["error"] },
  { re: /^the new version did not answer: (.*)$/s, key: "notAnswering", names: ["error"] },
  { re: /^the database's upgrade failed: (.*)$/s, key: "databaseFailed", names: ["error"] },
  { re: /^the joined machines did not follow: (.*)$/s, key: "machinesBehind", names: ["error"] },
];

/**
 * The line the agent ends a cause with when the lake is under DRBD (the
 * user's ruling of 2026-12-13): "Lake: …", how the update kept the lake.
 */
const LAKE: { re: RegExp; key: string; names: string[] }[] = [
  {
    re: /^Lake: the copy on (\S+) was kept apart during the update and reconnected after it; no dump was taken\.$/,
    key: "lakeKept",
    names: ["machine"],
  },
  {
    re: /^Lake: the copy on (\S+) was kept apart and reconnected; nothing changed\.$/,
    key: "lakeReleased",
    names: ["machine"],
  },
  {
    re: /^Lake: put back from the copy on (\S+), kept apart before the update\.$/,
    key: "lakeReverted",
    names: ["machine"],
  },
  {
    re: /^Lake: the copy on (\S+) is still kept apart as it was before the update; qd restore puts it back\.$/,
    key: "lakeStillApart",
    names: ["machine"],
  },
  {
    re: /^Lake: the copy on (\S+) was kept apart during the update; it reconnects at the next update \(the core did not answer\)\.$/,
    key: "lakeNotReleased",
    names: ["machine"],
  },
  {
    re: /^Lake: dumped on the machine holding it before the update \((.*)\)\.$/s,
    key: "lakeDumped",
    names: ["why"],
  },
];

/** The lake's line in the page's language; else as the agent wrote it. */
export function lakeLine(line: string, t: Translate): string {
  for (const { re, key, names } of LAKE) {
    const m = re.exec(line);
    if (!m) continue;
    const values: Record<string, string> = {};
    names.forEach((name, i) => (values[name] = m[i + 1] ?? ""));
    return t(key, values);
  }
  return line;
}

/**
 * An outcome's cause in the page's language when it is one of the agent's
 * known sentences; else as the agent wrote it. The lake's line, when the
 * cause ends with one, follows it.
 */
export function outcomeCause(cause: string, t: Translate, depth = 0): string {
  if (depth > 3) return cause;
  const lake = depth === 0 ? cause.indexOf("\nLake: ") : -1;
  if (lake >= 0) {
    const before = outcomeCause(cause.slice(0, lake), t, depth + 1);
    return `${before} ${lakeLine(cause.slice(lake + 1).trim(), t)}`;
  }
  for (const { re, key, names } of SENTENCES) {
    const m = re.exec(cause);
    if (!m) continue;
    const values: Record<string, string> = {};
    names.forEach((name, i) => {
      const value = m[i + 1] ?? "";
      values[name] = name === "reason" ? outcomeCause(value, t, depth + 1) : value;
    });
    const text = t(key, values);
    return values.rest ? `${text} ${values.rest}` : text;
  }
  return cause;
}
