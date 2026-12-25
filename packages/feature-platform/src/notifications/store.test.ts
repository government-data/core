import { describe, expect, it } from "vitest";
import { Connection, streamUrl, type StreamLike } from "./connection";
import {
  ago,
  applyEvent,
  dismiss,
  fromList,
  isStale,
  markRead,
  percent,
  shown,
  unreadCount,
} from "./store";
import type { NotificationItem, NotificationsList } from "./types";

function item(id: string, seq: number, over: Partial<NotificationItem> = {}): NotificationItem {
  return {
    id,
    key: `quality:cut:${id}`,
    producer: "quality",
    state: "running",
    title: { es: "Corte", en: "Cut" },
    detail: null,
    progress: { stage: { es: "Extrayendo", en: "Extracting" }, step: 2, steps: 4 },
    link: "/apps/quality",
    created_at: "2026-12-24T10:00:00.000Z",
    updated_at: `2026-12-24T10:00:${String(seq).padStart(2, "0")}.000Z`,
    state_changed_at: "2026-12-24T10:00:00.000Z",
    seq,
    removed: false,
    ...over,
  };
}

const unread = { read_at: null, dismissed_at: null };
const read = { read_at: "2026-12-24T10:05:00.000Z", dismissed_at: null };

describe("the bell's state", () => {
  it("counts what the person has not read", () => {
    const state = fromList({
      items: [item("a", 1, { personal: unread }), item("b", 2, { personal: read })],
      unread: 1,
      last_event_id: 2,
    });
    expect(unreadCount(state)).toBe(1);
    expect(state.lastEventId).toBe(2);
  });

  it("upserts by id: one operation advances, keeping what the person did", () => {
    let state = fromList({
      items: [item("a", 1, { personal: read })],
      unread: 0,
      last_event_id: 1,
    });
    // Progress only: still read.
    state = applyEvent(state, item("a", 5, { progress: { stage: null, step: 3, steps: 4 } }));
    expect(Object.keys(state.items)).toEqual(["a"]);
    expect(state.items.a.progress?.step).toBe(3);
    expect(unreadCount(state)).toBe(0);
    expect(state.lastEventId).toBe(5);
    // It ended after the read: unread again, an event now.
    state = applyEvent(
      state,
      item("a", 6, { state: "failed", state_changed_at: "2026-12-24T10:06:00.000Z" }),
    );
    expect(unreadCount(state)).toBe(1);
    expect(shown(state).events.map((i) => i.id)).toEqual(["a"]);
    expect(shown(state).running).toEqual([]);
    // Removed by its producer: gone.
    state = applyEvent(state, item("a", 7, { removed: true }));
    expect(state.items).toEqual({});
    expect(state.lastEventId).toBe(7);
  });

  it("marks read and dismisses", () => {
    const now = new Date("2026-12-24T11:00:00.000Z");
    let state = fromList({
      items: [item("a", 1, { personal: unread }), item("b", 2, { personal: unread })],
      unread: 2,
      last_event_id: 2,
    });
    state = markRead(state, now, ["a"]);
    expect(unreadCount(state)).toBe(1);
    state = markRead(state, now);
    expect(unreadCount(state)).toBe(0);
    state = dismiss(state, "b", now);
    expect(shown(state).running.map((i) => i.id)).toEqual(["a"]);
  });

  it("orders newest first and says how far and how long ago", () => {
    const state = fromList({
      items: [item("old", 1, { personal: unread }), item("new", 9, { personal: unread })],
      unread: 2,
      last_event_id: 9,
    });
    expect(shown(state).running.map((i) => i.id)).toEqual(["new", "old"]);
    expect(percent(item("a", 1))).toBe(50);
    expect(percent(item("a", 1, { progress: null }))).toBeNull();
    const now = new Date("2026-12-24T12:00:00.000Z");
    expect(ago("2026-12-24T11:59:30.000Z", now)).toEqual({ value: 30, unit: "s" });
    expect(ago("2026-12-24T10:00:00.000Z", now)).toEqual({ value: 2, unit: "h" });
    expect(ago("2026-12-21T12:00:00.000Z", now)).toEqual({ value: 3, unit: "d" });
    expect(isStale(item("a", 1), new Date("2026-12-25T10:00:02.000Z"))).toBe(true);
    expect(isStale(item("a", 1), new Date("2026-12-25T09:00:00.000Z"))).toBe(false);
    expect(isStale(item("a", 1, { state: "done" }), new Date("2027-01-01"))).toBe(false);
  });
});

/** A stream the test drives. */
class FakeStream implements StreamLike {
  readyState = 1;
  onerror: ((event: Event) => void) | null = null;
  listeners: Record<string, ((event: MessageEvent) => void)[]> = {};
  constructor(readonly url: string) {}
  addEventListener(type: string, listener: (event: MessageEvent) => void) {
    (this.listeners[type] ??= []).push(listener);
  }
  emit(type: string, data: unknown) {
    for (const l of this.listeners[type] ?? []) l({ data: JSON.stringify(data) } as MessageEvent);
  }
  close() {
    this.readyState = 2;
  }
}

describe("the bell's connection", () => {
  it("resumes after the list, replays what it missed and starts again when woken", async () => {
    let list: NotificationsList = {
      items: [item("a", 3, { personal: read })],
      unread: 0,
      last_event_id: 3,
    };
    const opened: FakeStream[] = [];
    const states: number[] = [];
    const c = new Connection({
      list: async () => list,
      open: (url) => {
        const s = new FakeStream(url);
        opened.push(s);
        return s;
      },
      onState: (s) => states.push(unreadCount(s)),
    });
    await c.start();
    expect(opened[0].url).toBe(streamUrl(3));
    expect(streamUrl(3)).toBe("/api/notifications/stream?after=3");

    // Live: a new one.
    opened[0].emit("notification", item("b", 4));
    expect(unreadCount(c.current())).toBe(1);
    // Replayed after a reconnect (with the person's state): same id, no copy.
    opened[0].emit("notification", item("b", 4, { personal: read }));
    expect(Object.keys(c.current().items).sort()).toEqual(["a", "b"]);
    expect(unreadCount(c.current())).toBe(0);

    // Read elsewhere: the list again.
    list = { items: [], unread: 0, last_event_id: 4 };
    opened[0].emit("refresh", {});
    await new Promise((r) => setTimeout(r, 0));
    expect(c.current().items).toEqual({});

    // Open: waking does nothing. Given up (401/502): woken, it starts again.
    c.wake();
    expect(opened.length).toBe(1);
    opened[0].readyState = 2;
    c.wake();
    await new Promise((r) => setTimeout(r, 0));
    expect(opened.length).toBe(2);
    expect(opened[1].url).toBe(streamUrl(4));
    expect(states.length).toBeGreaterThan(0);
  });
});
