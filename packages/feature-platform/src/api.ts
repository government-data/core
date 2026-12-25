import { sessionExpired } from "@knime-orchestador/feature-kit";
import { locale } from "@knime-orchestador/i18n";
import { tr } from "./i18n";
import type { NotificationsList } from "./notifications/types";
/**
 * The platform's data layer: types of what `/api/*` returns and a thin
 * `fetch` that sends the session cookie and, on mutations, the CSRF header
 * the backend requires.
 */

export interface Me {
  admin_id: string;
  is_admin: boolean;
  /** The application's version. */
  version?: string;
  /** The service account the request comes with, if any. */
  service_account?: string | null;
  /** The actions it may do on some resource (ADR 0016); `admin`, everything. */
  actions?: string[];
  /** Maintenance (everyone), or a new version, one rolled back or a critical
   * state (administrators). */
  update_notice?: UpdateNotice | null;
  /** The page a person starts on outside Government Data (quality decision
   * 0112: an owner of records lands on the owners' dashboard). */
  landing?: { module: string; url: string } | null;
}

/** The updates notice above every view. */
export type UpdateNotice =
  | { kind: "maintenance"; reason: string }
  | { kind: "critical" }
  | { kind: "rolled_back"; version: string; from: string }
  | {
      kind: "unsupported";
      /** The installed version withdrawn, or past its last supported day. */
      status: "withdrawn" | "unsupported";
      version: string;
      reason: string;
      until: string | null;
      update_to: string | null;
    }
  | {
      kind: "available";
      version: string;
      mode: UpdateMode;
      failed: boolean;
      /** It does not wait for the window (newer agents). */
      urgent?: boolean;
    };

/** What the release's index says of the installed version (newer agents). */
export interface UpdateSupport {
  status: "supported" | "unsupported" | "withdrawn";
  /** Its last supported day (YYYY-MM-DD), when one is set. */
  until: string | null;
  /** Why it was withdrawn. */
  reason: string;
  /** The newest version this installation may update to. */
  update_to: string | null;
}

/** A release origin as the agent shows it (sdk decisions 0032 and 0033):
 * never its ARNs or a secret. */
export interface OriginBrief {
  /** `s3://bucket[/prefix]` or `https://host/path` (agents of sdk decision
   * 0033; older ones say bucket and region only). */
  url?: string;
  /** roles-anywhere, access-key, mtls or none. */
  auth?: string;
  bucket: string;
  region: string;
  /** An S3-compatible service's address. */
  endpoint?: string | null;
  /** The registry its images are pulled from (`host[:port]`). */
  registry: string;
  /** ecr, basic, mtls or none. */
  registry_auth?: string;
  /** The index key's fingerprint. */
  index_key: string | null;
}

/** A move of the release origin announced and not taken yet, or failed. */
export interface OriginMove {
  to: OriginBrief;
  at: string;
  note: string;
  reason: string;
  fingerprint: string;
}

/** Where the installation takes its versions from, and its move (newer agents). */
export interface ReleaseOrigin {
  current: OriginBrief;
  moved: {
    at: string;
    how: "announced" | "by_hand" | "reverted" | string;
    from: OriginBrief;
    fingerprint: string;
  } | null;
  pending: OriginMove | null;
  failed: OriginMove | null;
}

export type UpdateMode = "manual" | "approval" | "automatic";

export interface UpdatePolicy {
  mode: UpdateMode;
  window: {
    /** 1 = Monday … 7 = Sunday. */
    days: number[];
    start: string;
    end: string;
    timezone: string;
  };
  max_drain_secs: number;
  skip_if_scheduled_within_secs: number;
  paused: boolean;
}

/** Where the server's update daemon is at. */
export type UpdatePhase =
  | "idle"
  | "prepared"
  | "draining"
  | "backing_up"
  | "applying"
  | "verifying"
  | "rolling_back"
  | "restoring"
  | "critical";

export type UpdateOutcomeKind =
  "updated" | "rolled_back" | "restored" | "critical" | "postponed" | "failed";

export interface UpdatesView {
  /** Whether the server's update agent ever asked for its orders or reported. */
  daemon: boolean;
  reported_at: string | null;
  /** When the agent last asked for its orders (every minute while it runs). */
  seen_at: string | null;
  /** It has not been heard from for more than 5 min. */
  stale: boolean;
  report: {
    phase: UpdatePhase | "";
    installed: string;
    available: { version: string; notes: string; urgent?: boolean } | null;
    target: { version: string } | null;
    failed: string[];
    last: {
      kind: UpdateOutcomeKind;
      version: string;
      from: string;
      detail: string;
      at: string;
    } | null;
    handled_request: string | null;
    warning: string | null;
    /** Since when it is in the current phase (newer daemons). */
    phase_since?: string | null;
    /** What happens inside the phase ("2 flows running"). */
    progress?: string | null;
    /** Whether the installed version is still supported (newer agents). */
    support?: UpdateSupport | null;
    /** The release origin and its move (newer agents, sdk decision 0032). */
    origin?: ReleaseOrigin | null;
  };
  policy: UpdatePolicy;
  policy_updated_at: string | null;
  policy_updated_by: string | null;
  pending_request: { id: string; at: string; by: string | null } | null;
  maintenance: { reason: string; started_at: string; until: string } | null;
  history: {
    kind: UpdateOutcomeKind;
    version: string;
    from_version: string;
    detail: string;
    at: string;
  }[];
}

/** An API error, with the readable message the backend returns. */
export class PlatformApiError extends Error {
  constructor(
    readonly status: number,
    message: string,
    /** The API's stable code (`code_review`, `conflict`...), if it came. */
    readonly code?: string,
  ) {
    super(message);
  }
}

function csrfHeader(): Record<string, string> {
  const token = document.cookie
    .split("; ")
    .find((row) => row.startsWith("csrf="))
    ?.slice("csrf=".length);
  return token ? { "x-csrf-token": token } : {};
}

async function request<T>(method: string, path: string, body?: unknown): Promise<T> {
  const response = await fetch(`/api${path}`, {
    method,
    credentials: "same-origin",
    headers: {
      ...(body === undefined ? {} : { "content-type": "application/json" }),
      ...(method === "GET" ? {} : csrfHeader()),
    },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  if (response.status === 401) {
    sessionExpired();
    throw new PlatformApiError(401, tr("platform:api.sessionExpired"));
  }
  if (!response.ok) throw await apiError(response);
  // No body: a 204, or a 202 of a request handled later.
  const text = await response.text();
  return (text ? JSON.parse(text) : undefined) as T;
}

/** The error of an unsuccessful response, with the API's message and code. */
async function apiError(response: Response): Promise<PlatformApiError> {
  let message = `Error ${response.status}`;
  let code: string | undefined;
  try {
    const payload = (await response.json()) as { message?: string; code?: string };
    if (payload.message) message = payload.message;
    code = payload.code;
  } catch {
    if (response.status === 413) message = tr("platform:api.chunkTooLarge");
  }
  return new PlatformApiError(response.status, message, code);
}

const get = <T>(path: string) => request<T>("GET", path);
const post = <T>(path: string, body?: unknown) => request<T>("POST", path, body ?? {});
const put = <T>(path: string, body: unknown) => request<T>("PUT", path, body);

export const platformApi = {
  me: () => get<Me>("/access/me"),

  /** The updates (`null` if the installation is not updated from here). */
  updates: () => get<UpdatesView | null>("/updates"),
  setUpdatePolicy: (policy: UpdatePolicy) => put<void>("/updates/policy", policy),
  /** "Update now": the server's service handles it in less than a minute. */
  requestUpdate: () => post<{ id: string; at: string }>("/updates/request"),

  /** The person's notifications (decision 0113). */
  notifications: () => get<NotificationsList>("/notifications"),
  readNotification: (id: string) => post<void>(`/notifications/${encodeURIComponent(id)}/read`),
  readAllNotifications: () => post<void>("/notifications/read-all"),
  dismissNotification: (id: string) =>
    post<void>(`/notifications/${encodeURIComponent(id)}/dismiss`),
};

const dateFormat = new Intl.DateTimeFormat(locale(), {
  dateStyle: "short",
  timeStyle: "medium",
});

export function formatDate(iso: string | null | undefined): string {
  return iso ? dateFormat.format(new Date(iso)) : "—";
}

/** Whether the actor may do `action` on some resource (`admin`, all). */
export function may(me: Me | undefined, action: string): boolean {
  return !!me && (me.is_admin || (me.actions ?? []).includes(action));
}
