/**
 * Settings → Lake's data buckets (quality decision 0114, amendment of
 * 2026-12-22), pure: what a bucket's row says, its lifecycle in words (read
 * only: the lake console edits it) and who reads it.
 */

import type { DataBucket, LifecycleRule } from "./machinesApi";
import { t } from "./i18n";

/** Where the lake console opens in the shell. */
export const LAKE_CONSOLE = "/apps/lake-rustfs/";

/** A bucket name a data bucket may have (the API checks it again). */
export function validDataBucket(name: string): boolean {
  return /^[a-z0-9][a-z0-9-]{1,61}[a-z0-9]$/.test(name) && !name.startsWith("qd-");
}

/** One rule in words; none when it expires nothing. */
export function ruleText(rule: LifecycleRule): string | undefined {
  const under = rule.prefix ? t("settings:lake.data.rule.under", { prefix: rule.prefix }) : "";
  const parts: string[] = [];
  if (rule.expire_days != null)
    parts.push(t("settings:lake.data.rule.expire", { under, days: rule.expire_days }));
  if (rule.noncurrent_days != null)
    parts.push(t("settings:lake.data.rule.noncurrent", { under, days: rule.noncurrent_days }));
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
 * The rows the card shows: the buckets asked for first, then the data
 * buckets, then the others, internal last.
 */
export function bucketRows(buckets: DataBucket[]): DataBucket[] {
  const rank = (b: DataBucket) => (b.pending ? 0 : b.data ? 1 : b.internal ? 3 : 2);
  return [...buckets].sort((a, b) => rank(a) - rank(b) || a.bucket.localeCompare(b.bucket));
}
