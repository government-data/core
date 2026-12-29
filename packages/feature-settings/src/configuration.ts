/**
 * The pure part of Settings → Entity configuration (decision 0114): a
 * release's items grouped as the page shows them, what is still pending,
 * which stage may be undone, the archive named in a `SHA256SUMS`.
 */
import type { Item, Mark, Stage, StagedView } from "./configurationApi";

/** The groups, in the order the page shows them (and loads them). */
export const GROUPS = [
  "sources",
  "datasets",
  "rules",
  "layouts",
  "documents",
  "campaigns",
  "schedules",
  "dashboards",
] as const;

export interface Entry {
  item: Item;
  mark: Mark | null;
  /** Neither loaded nor set aside. */
  pending: boolean;
}

export interface Group {
  group: string;
  entries: Entry[];
}

/** The items by group, in [`GROUPS`]' order; empty groups left out. */
export function grouped(view: Pick<StagedView, "items">): Group[] {
  const by = new Map<string, Entry[]>();
  for (const { item, mark } of view.items) {
    const list = by.get(item.group) ?? [];
    list.push({ item, mark, pending: !mark });
    by.set(item.group, list);
  }
  const order = [...GROUPS, ...[...by.keys()].filter((g) => !GROUPS.includes(g as never))];
  return order
    .filter((g) => by.has(g))
    .map((g) => ({
      group: g,
      entries: (by.get(g) ?? []).sort((a, b) => a.item.id.localeCompare(b.item.id)),
    }));
}

/** How many items are loaded, set aside and pending. */
export function counts(view: Pick<StagedView, "items">) {
  let loaded = 0;
  let aside = 0;
  for (const { mark } of view.items) {
    if (mark?.state === "loaded") loaded += 1;
    else if (mark?.state === "set_aside") aside += 1;
  }
  return { loaded, aside, pending: view.items.length - loaded - aside };
}

/** The stage still open (its conflicts not chosen), if any. */
export const openStage = (stages: Stage[]) => stages.find((s) => s.state === "conflicts");

/** The stage "Deshacer" acts on: the newest loaded one, when none is open. */
export function undoable(stages: Stage[]): Stage | undefined {
  if (openStage(stages)) return undefined;
  return [...stages].reverse().find((s) => s.state === "loaded");
}

/** A group's pending ids chosen all at once, or none when all were. */
export function toggleGroup(chosen: Set<string>, entries: Entry[]): Set<string> {
  const ids = entries.filter((e) => e.pending).map((e) => e.item.id);
  const next = new Set(chosen);
  const all = ids.length > 0 && ids.every((id) => next.has(id));
  for (const id of ids) {
    if (all) next.delete(id);
    else next.add(id);
  }
  return next;
}

/**
 * The items an item needs that are not chosen nor loaded, from the item
 * ids alone: a dataset its source, rules their dataset, a layout its source,
 * a campaign or schedule its datasets (when the item names one). The server
 * checks every need; this only proposes.
 */
export function suggested(view: Pick<StagedView, "items">, chosen: Set<string>): string[] {
  const known = new Map(view.items.map((x) => [x.item.id, x]));
  const out = new Set<string>();
  const want = (id: string) => {
    const x = known.get(id);
    // Already on the installation (the same, or made once): nothing to bring.
    const there = x?.item.change === "same" || x?.item.change === "exists";
    if (x && !x.mark && !there && !chosen.has(id)) out.add(id);
  };
  for (const id of chosen) {
    const x = known.get(id)?.item;
    if (!x) continue;
    if (x.group === "datasets" && x.source) want(`source:${x.source}`);
    if (x.group === "rules" && x.dataset) want(`dataset:${x.dataset}`);
    if (x.group === "layouts" && x.source) want(`source:${x.source}`);
    if ((x.group === "campaigns" || x.group === "schedules") && x.dataset)
      want(`dataset:${x.dataset}`);
  }
  return [...out].sort();
}

/** The archive a `SHA256SUMS` names (the first `.tar.gz`), if any. */
export function archiveInSums(sums: string): string | undefined {
  for (const line of sums.split("\n")) {
    const m = /^[0-9a-fA-F]{64}\s+\*?(\S+\.tar\.gz)\s*$/.exec(line.trim());
    if (m) return m[1];
  }
  return undefined;
}

/** Whether the orders should be read again soon: one still waits or runs. */
export const ordersRunning = (orders: { state: string }[]) =>
  orders.some((o) => o.state === "queued" || o.state === "taken");

/** Bytes as base64, for the upload's JSON. */
export function toBase64(bytes: Uint8Array): string {
  let out = "";
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) {
    out += String.fromCharCode(...bytes.subarray(i, i + chunk));
  }
  return btoa(out);
}
