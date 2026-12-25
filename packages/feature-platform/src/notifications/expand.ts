import type { NotificationFact, NotificationItem } from "./types";

/**
 * Opening a notification in the bell's panel (decision 0113, follow-up
 * "dar info sin redirigir"): a click opens it in place, one at a time, and
 * only its "View" button leaves the page. Pure, so it is tested alone.
 */

/** What a click on a notification's header does: the one open next, and
 * whether this click opened it (then it counts as read). */
export function toggle(open: string | null, id: string): { open: string | null; opened: boolean } {
  return open === id ? { open: null, opened: false } : { open: id, opened: true };
}

/** Where "View" leads, when the notification has a link (else no button). */
export function viewLink(item: Pick<NotificationItem, "link">): string | null {
  return item.link && item.link.startsWith("/") && !item.link.startsWith("//") ? item.link : null;
}

/** Its facts (an older core sends none). */
export function factsOf(item: Pick<NotificationItem, "facts">): NotificationFact[] {
  return item.facts ?? [];
}

/** How a fact is shown: a time (its moment), a link (a shell path to
 *  open), else its text. A time that does not read as one, or a link that
 *  is no shell path, is shown as text. */
export type FactView =
  { kind: "text"; text: string } | { kind: "time"; at: Date } | { kind: "link"; path: string };

export function factView(fact: NotificationFact): FactView {
  if (fact.kind === "time") {
    const at = new Date(fact.value);
    if (!Number.isNaN(at.getTime())) return { kind: "time", at };
  }
  if (fact.kind === "link") {
    const path = viewLink({ link: fact.value });
    if (path) return { kind: "link", path };
  }
  return { kind: "text", text: fact.value };
}

/** Whether the open one is still shown (it may have gone: removed, dismissed). */
export function stillOpen(open: string | null, shownIds: string[]): string | null {
  return open !== null && shownIds.includes(open) ? open : null;
}
