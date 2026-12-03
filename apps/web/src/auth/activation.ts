/**
 * Where an activation link lands once the password is chosen (`?next=`, a
 * path of this site: a campaign's link to the advisors' dashboard,
 * decision 0098), passed on to the sign-in, which checks it again.
 */
export function afterActivation(search: string): string {
  const next = new URLSearchParams(search).get("next") ?? "";
  const local = next.startsWith("/") && !next.startsWith("//") && !next.includes("\\");
  return local ? `/login?activated=1&next=${encodeURIComponent(next)}` : "/login?activated=1";
}
