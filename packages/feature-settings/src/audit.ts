/**
 * Settings → Audit's reading of the audit log (decision 0092): the filters
 * as `GET /audit/events`' query, and what a row shows that the API does not
 * name (the dataset and the kind read from the resource). The API checks
 * `admin:ViewAudit`.
 */

import type { components } from "@knime-orchestador/api-client";
import { request } from "./http";
import { t } from "./i18n";

export type AuditEvent = components["schemas"]["EventOut"];

/** The events a page asks for at a time. */
export const PAGE = 50;

/** The type of a view of values from the sources (decision 0069). */
export const VIEWED = "records_viewed";

/** The type of a person's read of silver through Trino (decision 0089). */
export const SILVER_READ = "silver_read";

export type Period = "day" | "week" | "month" | "custom";

export const PERIODS: Period[] = ["day", "week", "month", "custom"];

/** What the person filters by; empty texts filter nothing. */
export interface AuditFilters {
  period: Period;
  /** For `custom`: `YYYY-MM-DD`, the first day and the last (inclusive). */
  from: string;
  to: string;
  /** An event type, or empty for every one. */
  type: string;
  who: string;
  resource: string;
}

export const NO_FILTERS: AuditFilters = {
  period: "week",
  from: "",
  to: "",
  type: "",
  who: "",
  resource: "",
};

/** Every event type the API records, in the order the filter offers them. */
export const EVENT_TYPES = [
  "login_succeeded",
  "login_failed",
  "locked_out",
  "logged_out",
  "password_reset_requested",
  "password_reset_completed",
  "oauth_linked",
  "oauth_unlinked",
  "user_created",
  "activation_sent",
  "user_updated",
  "user_deleted",
  "resource_created",
  "resource_changed",
  "secrets_changed",
  "resource_deleted",
  "run_started",
  "draft_approved",
  "credentials_issued",
  "records_viewed",
  "join_token_issued",
  "join_token_used",
  "join_token_refused",
  "machine_approved",
  "machine_draining",
  "machine_retired",
  "machine_sessions_ended",
  "certificate_issued",
  "certificate_refused",
  "certificate_revoked",
  "certificate_adopted",
  "dolt_held",
  "dolt_released",
  "update_requested",
  "module_added",
  "module_removed",
  "module_purge_started",
  "module_purged",
  "module_secrets_rotated",
  "module_client_registered",
  "module_client_changed",
  "module_client_disabled",
  "module_client_deleted",
  "configuration_received",
  "configuration_refused",
  "configuration_landed",
  "configuration_dashboards",
  "silver_read",
  "service_account_created",
  "service_account_rotated",
  "service_account_disabled",
  "service_account_enabled",
  "service_account_deleted",
];

const HOUR = 3600;
const LAST: Record<Exclude<Period, "custom">, number> = {
  day: 24 * HOUR,
  week: 7 * 24 * HOUR,
  month: 30 * 24 * HOUR,
};

/** A `YYYY-MM-DD` day's first second in the person's time zone, epoch seconds. */
function dayStart(day: string, plusDays = 0): number | undefined {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(day);
  if (!m) return undefined;
  const at = new Date(Number(m[1]), Number(m[2]) - 1, Number(m[3]) + plusDays);
  return Math.floor(at.getTime() / 1000);
}

/** The period as `from` (inclusive) and `to` (exclusive), epoch seconds. */
export function range(f: AuditFilters, now: Date): { from?: number; to?: number } {
  if (f.period !== "custom") {
    return { from: Math.floor(now.getTime() / 1000) - LAST[f.period] };
  }
  return { from: dayStart(f.from), to: dayStart(f.to, 1) };
}

/**
 * The query of one page: the filters, `type` replaced by `fixedType` when
 * the tab fixes it, and the page after `before`.
 */
export function auditQuery(
  f: AuditFilters,
  now: Date,
  page: { fixedType?: string; before?: string } = {},
): string {
  const q = new URLSearchParams({ limit: String(PAGE) });
  const { from, to } = range(f, now);
  if (from !== undefined) q.set("from", String(from));
  if (to !== undefined) q.set("to", String(to));
  const type = page.fixedType ?? f.type;
  if (type) q.set("event_type", type);
  if (f.who.trim()) q.set("actor", f.who.trim());
  if (f.resource.trim()) q.set("resource", f.resource.trim());
  if (page.before) q.set("before", page.before);
  return q.toString();
}

/** One page of events. */
export const auditApi = {
  list: (query: string) => request<AuditEvent[]>("GET", `/audit/events?${query}`),
};

/** The dataset a resource names (`dataset/`, `catalog/`, `pipeline/<dataset>`). */
export function datasetOf(resource?: string | null): string | null {
  const m = /^(?:dataset|catalog|pipeline)\/([^/]+)/.exec(resource ?? "");
  return m ? m[1] : null;
}

/** What a view was of: the resource's first part (`source`, `dataset`, `lake`). */
export function kindOf(resource?: string | null): string {
  return (resource ?? "").split("/")[0] ?? "";
}

/** A key's label under `settings:audit.<group>`, or the key itself if none. */
export function labelOf(group: "type" | "purpose" | "kind", key: string): string {
  if (!key) return t("settings:audit.unknown");
  const text = t(`settings:audit.${group}.${key}`);
  return text.endsWith(`${group}.${key}`) ? key : text;
}
