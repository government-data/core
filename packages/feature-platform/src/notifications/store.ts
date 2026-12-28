import type { NotificationItem, NotificationsList, Personal } from "./types";

/**
 * What the bell holds, pure (no Solid, no fetch), so it is tested alone:
 * the person's notifications by id, each with what the person did with it,
 * and the newest event id seen (the stream resumes after it).
 */
export interface BellState {
  items: Record<string, NotificationItem & { personal: Personal }>;
  lastEventId: number;
}

/** A running operation not touched for this long has "no news". */
export const STALE_MS = 24 * 3600 * 1000;

const NONE: Personal = { read_at: null, dismissed_at: null };

export function emptyBell(): BellState {
  return { items: {}, lastEventId: 0 };
}

/** The bell as the list says it is now (the list wins over what was kept). */
export function fromList(list: NotificationsList): BellState {
  const items: BellState["items"] = {};
  for (const item of list.items) items[item.id] = { ...item, personal: item.personal ?? NONE };
  return { items, lastEventId: list.last_event_id };
}

const at = (iso: string | null | undefined) => (iso ? Date.parse(iso) : Number.NaN);

/** Read since its state last changed. */
export function isRead(item: NotificationItem & { personal: Personal }): boolean {
  return at(item.personal.read_at) >= at(item.state_changed_at);
}

/** Dismissed, and its state did not change since. */
export function isHidden(item: NotificationItem & { personal: Personal }): boolean {
  return at(item.personal.dismissed_at) >= at(item.state_changed_at);
}

/**
 * One event of the stream: the same id is the same operation (it advances,
 * it ends); a removed one goes. A live event has no `personal`: what the
 * person did is kept, and a change of state makes it unread again by itself.
 */
export function applyEvent(state: BellState, event: NotificationItem): BellState {
  const items = { ...state.items };
  if (event.removed) {
    delete items[event.id];
  } else {
    const personal = event.personal ?? items[event.id]?.personal ?? NONE;
    items[event.id] = { ...event, personal };
  }
  return { items, lastEventId: Math.max(state.lastEventId, event.seq) };
}

/** The person read these (or every one, `ids` absent), as of `now`. */
export function markRead(state: BellState, now: Date, ids?: string[]): BellState {
  const items = { ...state.items };
  const when = now.toISOString();
  for (const id of ids ?? Object.keys(items)) {
    const item = items[id];
    if (item) items[id] = { ...item, personal: { ...item.personal, read_at: when } };
  }
  return { ...state, items };
}

/** The person dismissed one. */
export function dismiss(state: BellState, id: string, now: Date): BellState {
  const item = state.items[id];
  if (!item) return state;
  const when = now.toISOString();
  return {
    ...state,
    items: { ...state.items, [id]: { ...item, personal: { read_at: when, dismissed_at: when } } },
  };
}

/** What is shown, newest change first: in progress, then the events. */
export function shown(state: BellState) {
  const visible = Object.values(state.items)
    .filter((i) => !isHidden(i))
    .sort((a, b) => at(b.updated_at) - at(a.updated_at) || b.seq - a.seq);
  return {
    running: visible.filter((i) => i.state === "running"),
    events: visible.filter((i) => i.state !== "running"),
  };
}

/** How many shown ones the person has not read. */
export function unreadCount(state: BellState): number {
  return Object.values(state.items).filter((i) => !isHidden(i) && !isRead(i)).length;
}

/** A running operation without news for a day. */
export function isStale(item: NotificationItem, now: Date): boolean {
  return item.state === "running" && now.getTime() - at(item.updated_at) >= STALE_MS;
}

/** «45 s», «3 min», «2 h», «4 d»: how long ago, short. */
export function ago(iso: string, now: Date): { value: number; unit: "s" | "min" | "h" | "d" } {
  const secs = Math.max(0, Math.round((now.getTime() - at(iso)) / 1000));
  if (secs < 60) return { value: secs, unit: "s" };
  const mins = Math.floor(secs / 60);
  if (mins < 60) return { value: mins, unit: "min" };
  const hours = Math.floor(mins / 60);
  if (hours < 24) return { value: hours, unit: "h" };
  return { value: Math.floor(hours / 24), unit: "d" };
}

/** The step of steps as a percentage, when the operation counts them. */
export function percent(item: NotificationItem): number | null {
  const p = item.progress;
  if (!p?.step || !p.steps) return null;
  return Math.round((p.step / p.steps) * 100);
}
