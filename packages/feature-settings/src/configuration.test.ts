import { describe, expect, it } from "vitest";
import {
  archiveInSums,
  counts,
  grouped,
  ordersRunning,
  suggested,
  toBase64,
  toggleGroup,
  undoable,
} from "./configuration";
import type { Item, Mark, Stage } from "./configurationApi";

const item = (id: string, group: string, extra: Partial<Item> = {}): Item => ({
  id,
  group,
  name: id.split(":")[1] ?? id,
  change: "new",
  ...extra,
});
const loaded: Mark = { state: "loaded", stage: 1, by: "a", at: "2026-12-28T10:00:00Z" };
const view = {
  items: [
    { item: item("rules:asesores/correo.yaml", "rules", { dataset: "asesores" }), mark: null },
    { item: item("dataset:asesores", "datasets", { source: "sqlserver" }), mark: loaded },
    { item: item("dataset:clientes", "datasets", { source: "sqlserver" }), mark: null },
    { item: item("source:sqlserver", "sources"), mark: loaded },
    { item: item("dashboards", "dashboards"), mark: { ...loaded, state: "set_aside" as const } },
  ],
};
const stage = (n: number, state: Stage["state"]): Stage => ({
  n,
  items: [],
  state,
  conflicts: [],
  by: "a",
  at: "2026-12-28T10:00:00Z",
});

describe("entity configuration", () => {
  it("groups items in the page's order and counts them", () => {
    expect(grouped(view).map((g) => g.group)).toEqual([
      "sources",
      "datasets",
      "rules",
      "dashboards",
    ]);
    expect(counts(view)).toEqual({ loaded: 2, aside: 1, pending: 2 });
  });

  it("toggles a group's pending items only", () => {
    const datasets = grouped(view)[1].entries;
    const on = toggleGroup(new Set(), datasets);
    expect([...on]).toEqual(["dataset:clientes"]);
    expect([...toggleGroup(on, datasets)]).toEqual([]);
  });

  it("proposes the needs not chosen nor loaded", () => {
    expect(suggested(view, new Set(["rules:asesores/correo.yaml"]))).toEqual([]);
    const v = {
      items: [
        ...view.items,
        { item: item("rules:clientes/x.yaml", "rules", { dataset: "clientes" }), mark: null },
      ],
    };
    expect(suggested(v, new Set(["rules:clientes/x.yaml"]))).toEqual(["dataset:clientes"]);
  });

  it("undoes only the newest loaded stage, none while one is open", () => {
    expect(undoable([stage(1, "loaded"), stage(2, "undone")])?.n).toBe(1);
    expect(undoable([stage(1, "loaded"), stage(2, "conflicts")])).toBeUndefined();
    expect(undoable([])).toBeUndefined();
  });

  it("reads the archive's name from SHA256SUMS", () => {
    const sums = `${"a".repeat(64)}  configuration-0.1.3.tar.gz\n`;
    expect(archiveInSums(sums)).toBe("configuration-0.1.3.tar.gz");
    expect(archiveInSums("nothing")).toBeUndefined();
  });

  it("knows when orders still run, and encodes bytes", () => {
    expect(ordersRunning([{ state: "done" }, { state: "taken" }])).toBe(true);
    expect(ordersRunning([{ state: "failed" }])).toBe(false);
    expect(toBase64(new TextEncoder().encode("bytes"))).toBe("Ynl0ZXM=");
  });
});
