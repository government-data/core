/**
 * The typed API client (bead authapp-a05b92).
 *
 * `schema.ts` is generated from the backend's OpenAPI spec (`pnpm gen:api` at
 * the repo root) — the contract is the only boundary between front and back,
 * with no hand-maintained duplicate types. This module wraps `openapi-fetch`
 * with that schema so every path, request body, query param, and response is
 * checked against the spec at compile time.
 */

import createClient, { type Client } from "openapi-fetch";
import type { paths } from "./schema";

/** Options for {@link createApiClient}. */
export interface ApiClientOptions {
  /**
   * Base URL the API is served from. Defaults to `/api` — the path Traefik
   * routes to the backend (it strips the prefix before the request reaches
   * axum), so the same-origin admin app needs no configuration.
   */
  baseUrl?: string;
}

/**
 * Build a typed client bound to the backend's OpenAPI schema.
 *
 * `credentials: "include"` sends the `HttpOnly` session cookie on every call,
 * which is how the cookie-based session (see the backend's session docs) is
 * carried — the client never handles a token itself.
 */
export function createApiClient(options: ApiClientOptions = {}): Client<paths> {
  const client = createClient<paths>({
    baseUrl: options.baseUrl ?? "/api",
    credentials: "include",
  });
  client.use({
    onResponse({ request, response }) {
      if (usedTheSession(request.url, response.status)) noteSessionUsed();
    },
  });
  return client;
}

/**
 * Where the last answered request is kept (ms since the epoch), shared by
 * every tab of this site: the shell's session guard reads it (feature-kit's
 * `SESSION_USED_KEY`, the same name) to tell, with no request, whether the
 * session may have lapsed while the person was away.
 */
export const SESSION_USED_KEY = "qd.session.used";

/**
 * Whether an answer to `url` with `status` used the session (slid its idle
 * window): any answer under 400 but the session's own status route, which
 * reads it without using it.
 */
export function usedTheSession(url: string, status: number): boolean {
  if (status >= 400) return false;
  const path = url.split("?")[0] ?? "";
  return !path.endsWith("/auth/session");
}

/** What of `localStorage` this needs (the package builds without the DOM's types). */
interface KeptValues {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

/** The session was used now: kept for every tab (never moved back). */
export function noteSessionUsed(now: number = Date.now()): void {
  try {
    const storage = (globalThis as { localStorage?: KeptValues }).localStorage;
    if (!storage) return;
    const before = Number(storage.getItem(SESSION_USED_KEY));
    if (!(before > now)) storage.setItem(SESSION_USED_KEY, String(now));
  } catch {
    // Storage refused (private mode, quota): the guard asks the server instead.
  }
}

export type { paths, components } from "./schema";
