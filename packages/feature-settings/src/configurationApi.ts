/**
 * Settings → Entity configuration (decision 0114): the core's orders for
 * the update agent (`/api/configuration/orders…`) and the catalog's module's
 * staged releases (`/quality/api/quality/configuration/…`, same site, the
 * same session and CSRF cookie).
 */
import { sessionExpired } from "@knime-orchestador/feature-kit";
import { csrfHeader } from "./http";
import { t } from "./i18n";

/** A refusal as the page reads it: the status and the body as it came. */
export class ConfigApiError extends Error {
  constructor(
    public status: number,
    public code: string,
    public body: Record<string, unknown>,
  ) {
    super(code || String(status));
  }
}

async function call<T>(method: string, url: string, body?: unknown): Promise<T> {
  let response: Response;
  try {
    response = await fetch(url, {
      method,
      credentials: "same-origin",
      headers: {
        ...(body === undefined ? {} : { "content-type": "application/json" }),
        ...(method === "GET" ? {} : csrfHeader()),
      },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
  } catch {
    // No answer at all (the network dropped): said as such, not thrown raw.
    throw new ConfigApiError(0, "unreachable", {});
  }
  if (response.status === 401) {
    sessionExpired();
    throw new ConfigApiError(401, "expired", {});
  }
  if (response.status === 204) return undefined as T;
  let payload: Record<string, unknown> = {};
  try {
    payload = (await response.json()) as Record<string, unknown>;
  } catch {
    // No JSON body: the status says it.
  }
  if (!response.ok) {
    const code = String(payload.error ?? payload.code ?? "");
    throw new ConfigApiError(response.status, code, payload);
  }
  return payload as T;
}

export interface SeedAsked {
  server: string;
  port?: number | null;
  sql_user?: string | null;
  reader?: string | null;
  source?: string | null;
  until?: number | null;
  dry_run?: boolean;
}

export interface ConfigOrder {
  id: string;
  kind: "upload" | "seed";
  by: string;
  at: string;
  state: "queued" | "taken" | "done" | "failed" | "expired" | "lost";
  name?: string | null;
  seed?: SeedAsked | null;
  version?: string | null;
  detail: string;
  lines: string[];
}

export interface Item {
  id: string;
  group: string;
  name: string;
  dataset?: string;
  source?: string;
  change: "new" | "changed" | "same" | "removes" | "exists";
}

export interface Mark {
  state: "loaded" | "set_aside";
  stage?: number | null;
  by: string;
  at: string;
}

export interface Conflict {
  dataset: string;
  file: string;
  exported?: boolean;
}

export interface Stage {
  n: number;
  items: string[];
  state: "conflicts" | "loaded" | "abandoned" | "undone";
  conflicts: Conflict[];
  by: string;
  at: string;
  closed_by?: string | null;
  closed_at?: string | null;
}

export interface Release {
  version: string;
  state: string;
  datasets: string[];
  /** Received to be loaded in stages (a release brought here). */
  staged?: boolean;
}

export interface StagedView {
  release: Release & { source_tag?: string; operator?: string };
  items: { item: Item; mark: Mark | null }[];
  stages: Stage[];
  seed: { step: string; description: string }[];
  sources: string[];
}

export interface Change {
  item: string;
  before: string | null;
  after: string | null;
}

export interface Plan {
  version: string;
  changes: Change[];
  refused: Refusal | null;
}

export interface Refusal {
  error: string;
  missing?: { item: string; needs: string[] }[];
  detail?: string;
}

export interface StepAnswer {
  state: string;
  stage?: number;
  conflicts?: Conflict[];
  release?: string;
  kept?: string[];
}

const Q = "/quality/api/quality/configuration";
const enc = encodeURIComponent;

export const configurationApi = {
  orders: () =>
    call<{ orders: ConfigOrder[]; may_load: boolean }>("GET", "/api/configuration/orders"),
  upload: (name: string, archive: string, sums: string) =>
    call<ConfigOrder>("POST", "/api/configuration/orders/upload", { name, archive, sums }),
  seed: (body: SeedAsked & { sql_password: string; reader_password: string }) =>
    call<ConfigOrder>("POST", "/api/configuration/orders/seed", body),
  releases: () => call<{ releases: Release[] }>("GET", Q),
  view: (v: string) => call<StagedView>("GET", `${Q}/${enc(v)}/stages`),
  plan: (v: string, items: string[]) => call<Plan>("POST", `${Q}/${enc(v)}/stages/plan`, { items }),
  load: (v: string, items: string[]) =>
    call<StepAnswer>("POST", `${Q}/${enc(v)}/stages`, { items }),
  finish: (v: string) => call<StepAnswer>("POST", `${Q}/${enc(v)}/stages/finish`, {}),
  abandon: (v: string) => call<StepAnswer>("POST", `${Q}/${enc(v)}/stages/abandon`, {}),
  undo: (v: string) => call<StepAnswer>("POST", `${Q}/${enc(v)}/stages/undo`, {}),
  resolve: (v: string, c: Conflict, choice: "local" | "release") =>
    call<{ conflicts: Conflict[] }>(
      "PUT",
      `${Q}/${enc(v)}/stages/conflicts/${enc(c.dataset)}/${enc(c.file)}`,
      { choice },
    ),
  setAside: (v: string, items: string[], aside: boolean) =>
    call<{ release: string }>("PUT", `${Q}/${enc(v)}/items`, { items, set_aside: aside }),
};

/** A refusal in words, es/en: the known codes first, then the status. */
export function refusalText(e: unknown): string {
  if (!(e instanceof ConfigApiError)) return e instanceof Error ? e.message : String(e);
  const known = `settings:configuration.errors.${e.code}`;
  const said = e.code ? t(known) : "";
  if (said && said !== known) return said;
  if (e.status === 403) return t("settings:configuration.errors.forbidden");
  if (e.status === 404) return t("settings:configuration.errors.not_found");
  const message = typeof e.body.message === "string" ? e.body.message : "";
  return message || t("settings:api.error", { status: e.status });
}
