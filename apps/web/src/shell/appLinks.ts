import type { AccountApp } from "../auth/api";

/** Where an entry opens: inside (`/apps/<id>`) when it has an id. */
export function appHref(app: AccountApp): string {
  const framed = (app.kind === "app" || app.kind === "module") && app.id;
  return framed ? `/apps/${encodeURIComponent(app.id ?? "")}` : app.url;
}

/** The id of the application open now (`/apps/<id>/…`), if one is. */
export function openApp(pathname: string): string | undefined {
  const m = /^\/apps\/([^/]+)/.exec(pathname);
  return m ? decodeURIComponent(m[1]) : undefined;
}
