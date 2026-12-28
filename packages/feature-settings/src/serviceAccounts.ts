/**
 * Service accounts' pure helpers (ADR 0016; quality decision 0114): the
 * state Settings shows, and the expiry a chosen day means.
 */
import type { ServiceAccount } from "./iamApi";

/** Whether its token is taken now: disabled first, then expired. */
export type ServiceAccountState = "active" | "disabled" | "expired";

export function serviceAccountState(
  sa: Pick<ServiceAccount, "disabled_at" | "expires_at">,
  now: Date = new Date(),
): ServiceAccountState {
  if (sa.disabled_at) return "disabled";
  if (sa.expires_at && new Date(sa.expires_at).getTime() <= now.getTime()) return "expired";
  return "active";
}

/**
 * The expiry a `YYYY-MM-DD` day chosen in the form means: its last second in
 * the person's time zone, as ISO; `null` for no day (it does not expire) or
 * something that is not a day.
 */
export function expiryOfDay(day: string): string | null {
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(day);
  if (!m) return null;
  const at = new Date(Number(m[1]), Number(m[2]) - 1, Number(m[3]), 23, 59, 59);
  if (at.getDate() !== Number(m[3])) return null;
  return at.toISOString();
}
