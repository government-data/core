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
