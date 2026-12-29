/**
 * Whether a Settings section opened by its address is shown: the menu and
 * the home page show a section's card only to whoever may do its action
 * (ADR 0016); a section opened by URL decides the same way here, so a
 * person without the action sees "no access" instead of a page whose
 * calls the API refuses (403). An unreadable `/access/me` shows the page:
 * the API still decides.
 */
import { may, type Me } from "./api";

export type SectionAccess = "wait" | "show" | "refuse";

export function sectionAccess(
  state: "unresolved" | "pending" | "ready" | "refreshing" | "errored",
  me: Me | undefined,
  action: string | readonly string[],
): SectionAccess {
  if (state === "errored") return "show";
  if (state !== "ready" && state !== "refreshing") return "wait";
  const any = typeof action === "string" ? [action] : action;
  return any.some((a) => may(me, a)) ? "show" : "refuse";
}
