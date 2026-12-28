import { localPath } from "./returnPath";

/**
 * Where an activation link lands once the password is chosen (`?next=`, a
 * path of this site: a campaign's link to the advisors' dashboard,
 * decision 0098), passed on to the sign-in, which checks it again.
 */
export function afterActivation(search: string, origin?: string): string {
  const next = localPath(new URLSearchParams(search).get("next"), origin);
  return next ? `/login?activated=1&next=${encodeURIComponent(next)}` : "/login?activated=1";
}
