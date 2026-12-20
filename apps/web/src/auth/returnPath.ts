/**
 * The one check for every return path this app takes (`?next=` of the
 * sign-in, the common account's pages, an activation link): `value` if it is
 * a path of this site, else `undefined`.
 *
 * Decided the way the browser will read it, not by string prefixes: browsers
 * drop tab, CR and LF from a URL and read `\` as `/`, so `/\t/evil.com`
 * passes a "no `//`" test and still opens `//evil.com`. Control characters
 * and backslashes are refused outright; the rest is resolved against this
 * site and kept only when it stays on it.
 */
export function localPath(value: string | null | undefined, origin?: string): string | undefined {
  if (!value || !value.startsWith("/")) return undefined;
  if (hasForbidden(value)) return undefined;
  const site = origin ?? window.location.origin;
  let url: URL;
  try {
    url = new URL(value, site);
  } catch {
    return undefined;
  }
  return url.origin === new URL(site).origin ? value : undefined;
}

/** A C0 control (tab, CR and LF among them), DEL or a backslash. */
export function hasForbidden(value: string): boolean {
  for (let i = 0; i < value.length; i++) {
    const c = value.charCodeAt(i);
    if (c < 0x20 || c === 0x7f || c === 0x5c) return true;
  }
  return false;
}
