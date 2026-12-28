/**
 * Settings → Lake's data buckets (quality decision 0114, amendment of
 * 2026-12-22), pure: what a bucket's row says, its lifecycle in words (read
 * only: the lake console edits it) and who reads it.
 */

import type { DataBucket, LifecycleRule } from "./machinesApi";
import { t } from "./i18n";

/** Where the lake console opens in the shell. */
export const LAKE_CONSOLE = "/apps/lake-rustfs/";

/** Whether a data bucket may be marked for layers (`maint`, `maint-…` may not). */
export function mayHoldLayers(name: string): boolean {
  return validDataBucket(name) && name !== "maint" && !name.startsWith("maint-");
}

/** Whether a rule expires or moves current objects (a layers bucket refuses it). */
export function touchesCurrent(rule: LifecycleRule): boolean {
  return (
    rule.enabled &&
    (rule.expire_days != null || rule.expire_date != null || rule.transition_days != null)
  );
}

/** A layers bucket's line; or, for a data bucket, why it cannot be marked yet. */
export function layersLine(bucket: DataBucket): string | undefined {
  if (bucket.layers && bucket.internal) return t("settings:lake.data.layersPlatform");
  if (bucket.layers) return t("settings:lake.data.layersOn");
  if (!bucket.data) return undefined;
  const refused = (bucket.lifecycle ?? [])
    .map((r, i) => (touchesCurrent(r) ? (r.id ?? `#${i + 1}`) : undefined))
    .filter((r): r is string => !!r);
  if (refused.length > 0)
    return t("settings:lake.data.layersBlocked", { rules: refused.join(", ") });
  return undefined;
}

/**
 * A layers bucket's Trino catalogs, named after it (core decision 0112,
 * 2026-12-23: no bucket goes unnamed); none for any other bucket.
 */
export function catalogsLine(bucket: DataBucket): string | undefined {
  const catalogs = bucket.catalogs ?? [];
  if (catalogs.length === 0) return undefined;
  return t("settings:lake.data.catalogs", { catalogs: catalogs.join(", ") });
}

/** A bucket name a data bucket may have (the API checks it again). */
export function validDataBucket(name: string): boolean {
  return /^[a-z0-9][a-z0-9-]{1,61}[a-z0-9]$/.test(name) && !name.startsWith("qd-");
}

/** One rule in words; none when it expires nothing. */
export function ruleText(rule: LifecycleRule): string | undefined {
  const under = rule.prefix ? t("settings:lake.data.rule.under", { prefix: rule.prefix }) : "";
  const parts: string[] = [];
  if (rule.expire_days != null)
    parts.push(t("settings:lake.data.rule.expire", { under, count: rule.expire_days }));
  if (rule.expire_date != null)
    parts.push(t("settings:lake.data.rule.expireDate", { under, date: rule.expire_date }));
  if (rule.transition_days != null)
    parts.push(t("settings:lake.data.rule.transition", { under, count: rule.transition_days }));
  if (rule.noncurrent_days != null)
    parts.push(t("settings:lake.data.rule.noncurrent", { under, count: rule.noncurrent_days }));
  if (parts.length === 0) return undefined;
  const text = parts.join("; ");
  return rule.enabled ? text : `${text} ${t("settings:lake.data.rule.disabled")}`;
}

/** A data bucket's rotation in one line. */
export function lifecycleLine(bucket: DataBucket): string {
  if (bucket.lifecycle == null) return t("settings:lake.data.lifecycleUnknown");
  const rules = bucket.lifecycle.map(ruleText).filter((r): r is string => !!r);
  if (rules.length === 0) return t("settings:lake.data.noRotation");
  return t("settings:lake.data.lifecycle", { rules: rules.join("; ") });
}

/** Who reads a data bucket, in one line. */
export function readersLine(bucket: DataBucket): string {
  if (bucket.readers.length === 0) return t("settings:lake.data.noReaders");
  const readers = bucket.readers
    .map((r) => `${r.holder} (${r.prefix || t("settings:lake.data.wholeBucket")})`)
    .join(", ");
  return t("settings:lake.data.readers", { readers });
}

/** What asks for a bucket not marked yet, in one line. */
export function pendingLine(bucket: DataBucket): string {
  const asks = bucket.readers
    .map((r) => `${r.holder} (${r.prefix || t("settings:lake.data.wholeBucket")})`)
    .join(", ");
  const where = bucket.in_lake
    ? t("settings:lake.data.pendingMark")
    : t("settings:lake.data.pendingCreate");
  return `${t("settings:lake.data.pendingBy", { readers: asks })} ${where}`;
}

/**
 * The rows the card shows: every bucket of the lake but the platform's
 * internal ones (`qd-…`: stores, backups, Loki's and Mimir's), which are
 * never offered nor markable; the one holding layers (`qd-lake`) stays,
 * last. The buckets asked for first, then the data buckets, then those
 * not marked.
 */
export function bucketRows(buckets: DataBucket[]): DataBucket[] {
  const rank = (b: DataBucket) => (b.pending ? 0 : b.data ? 1 : b.internal ? 3 : 2);
  return buckets
    .filter((b) => !b.internal || b.layers)
    .sort((a, b) => rank(a) - rank(b) || a.bucket.localeCompare(b.bucket));
}

/** The tone of a bucket's kind: a data bucket is in use, one asked for and
 *  not made yet warns, internal and unmarked ones are muted. */
export function bucketTone(b: DataBucket): "ok" | "warn" | "muted" {
  if (b.internal) return "muted";
  if (b.data) return "ok";
  return b.pending ? "warn" : "muted";
}
