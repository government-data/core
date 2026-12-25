import { describe, expect, it } from "vitest";
import { factsOf, stillOpen, toggle, viewLink } from "./expand";
import { emptyBell, applyEvent, isRead, markRead } from "./store";
import type { NotificationItem } from "./types";

function item(over: Partial<NotificationItem> = {}): NotificationItem {
  return {
    id: "a",
    key: "quality:cut:1",
    producer: "quality",
    state: "done",
    title: { es: "Corte", en: "Cut" },
    detail: null,
    progress: null,
    link: null,
    created_at: "2026-12-24T10:00:00.000Z",
    updated_at: "2026-12-24T10:05:00.000Z",
    state_changed_at: "2026-12-24T10:05:00.000Z",
    seq: 1,
    removed: false,
    ...over,
  };
}

describe("opening a notification in place", () => {
  it("opens one, closes it again, and another replaces it", () => {
    expect(toggle(null, "a")).toEqual({ open: "a", opened: true });
    expect(toggle("a", "a")).toEqual({ open: null, opened: false });
    expect(toggle("a", "b")).toEqual({ open: "b", opened: true });
  });

  it("reads it when it opens, not when it closes", () => {
    let bell = applyEvent(emptyBell(), item());
    expect(isRead(bell.items.a!)).toBe(false);
    const click = toggle(null, "a");
    if (click.opened) bell = markRead(bell, new Date("2026-12-24T10:06:00Z"), ["a"]);
    expect(isRead(bell.items.a!)).toBe(true);
    expect(toggle(click.open, "a").opened).toBe(false);
  });

  it("offers View only with a link of the shell", () => {
    expect(viewLink(item({ link: "/settings/updates" }))).toBe("/settings/updates");
    expect(viewLink(item({ link: null }))).toBeNull();
    expect(viewLink(item({ link: "" }))).toBeNull();
    expect(viewLink(item({ link: "//evil.example" }))).toBeNull();
    expect(viewLink(item({ link: "https://evil.example" }))).toBeNull();
  });

  it("lists its facts, none from an older core", () => {
    const facts = [{ label: { es: "Desde", en: "From" }, value: "1.4.1" }];
    expect(factsOf(item({ facts }))).toEqual(facts);
    expect(factsOf(item())).toEqual([]);
  });

  it("forgets the open one once it is no longer shown", () => {
    expect(stillOpen("a", ["a", "b"])).toBe("a");
    expect(stillOpen("a", ["b"])).toBeNull();
    expect(stillOpen(null, ["a"])).toBeNull();
  });
});
