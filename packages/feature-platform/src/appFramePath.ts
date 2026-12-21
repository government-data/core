/**
 * Where an application's frame points (AppFrame) and how its address shows
 * in Government Data's: `/apps/<id>/<rest>` opens the application at
 * `<base><rest>`, and the frame's own navigation is written back the same
 * way, so a deep link, a reload, back and forward land on the same page.
 *
 * A module's entry is a path of this site (its menu's `path`, `/bi/`,
 * `/docs/es/`…): its base is that path's first segment (`/bi/`, `/docs/`),
 * where the module's route lives. An application's entry (`kind: app`) is
 * an https address of this domain: its base is its origin's root.
 */

/** The path under which the application's pages live. */
export function frameBase(entry: string): string {
  const path = entry.startsWith("/") ? entry : safePath(entry);
  const first = path.split("/").find((s) => s !== "");
  return first ? `/${first}/` : "/";
}

function safePath(url: string): string {
  try {
    return new URL(url).pathname;
  } catch {
    return "/";
  }
}

/**
 * The frame's address for Government Data's `rest` (what follows
 * `/apps/<id>/`), with its query and fragment: the entry itself without
 * one. A rest that would leave the base (`..`, `//`, `\`) opens the entry.
 */
export function frameSrc(entry: string, rest: string, search = "", hash = ""): string {
  const clean = rest.replace(/^\/+/, "");
  if (!clean && !search && !hash) return entry;
  if (/(^|\/)\.\.?(\/|$)|\/\/|\\/.test(clean)) return entry;
  const base = frameBase(entry);
  const origin = entry.startsWith("/") ? "" : safeOrigin(entry);
  return `${origin}${base}${clean}${search}${hash}`;
}

function safeOrigin(url: string): string {
  try {
    return new URL(url).origin;
  } catch {
    return "";
  }
}

/**
 * Government Data's address for the frame's page (`path`, `search`, `hash` of
 * its location), or `undefined` when it is outside the application's base
 * (its sign-in passing through Government Data's pages, say): then Quality
 * Data's address stays as it was.
 */
export function shellPath(
  id: string,
  entry: string,
  path: string,
  search = "",
  hash = "",
): string | undefined {
  const base = frameBase(entry);
  if (path !== base.slice(0, -1) && !path.startsWith(base)) return undefined;
  const rest = path.slice(base.length);
  return `/apps/${encodeURIComponent(id)}${rest ? `/${rest}` : ""}${search}${hash}`;
}

/**
 * `search` without the query parameters named (its entry's `transient`):
 * what a page carries only while it is open, as Grafana's `timezone`, stays
 * out of Government Data's address and of a frame opened from it.
 */
export function withoutParams(search: string, names: readonly string[] = []): string {
  if (!names.length || !search || search === "?") return search;
  const params = new URLSearchParams(search);
  let dropped = false;
  for (const name of names) {
    if (params.has(name)) {
      params.delete(name);
      dropped = true;
    }
  }
  if (!dropped) return search;
  const rest = params.toString();
  return rest ? `?${rest}` : "";
}

/**
 * Whether a frame's page is Government Data's own sign-in (`/login`, with or
 * without a trailing slash): an app sent there has lost its session, and the
 * shell, not the frame, goes to sign in.
 */
export function isSignInPage(pathname: string): boolean {
  return pathname === "/login" || pathname === "/login/";
}
