import { afterEach, describe, expect, it, vi } from "vitest";
import { createApiClient } from "@knime-orchestador/api-client";
import {
  anySyncing,
  copyLine,
  drbdActions,
  isFloatingAddress,
  roleLine,
  spaceLine,
  warnings,
} from "./lakeDrbd";
import { machinesApiWith, type LakeDrbd, type LakeDrbdNode } from "./machinesApi";

const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });

/** A node as the API answers it: everything empty but what is given. */
const node = (given: Partial<LakeDrbdNode>): LakeDrbdNode => ({
  machine: "lake-1",
  role: "lake",
  node_id: 0,
  state: "active",
  evict: false,
  drbd_role: "Secondary",
  disk_state: "UpToDate",
  sync_percent: null,
  quorum: true,
  peers: [],
  disk_bytes: null,
  fs_bytes: null,
  fs_free_bytes: null,
  kernels_without_drbd: [],
  reported_at: null,
  ...given,
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("the lake's copies", () => {
  const primary = node({ machine: "lake-1", drbd_role: "Primary" });
  const replica = node({ machine: "lake-2", role: "lake-replica", node_id: 1 });

  it("offer a switch on the primary and a removal on a replica, only with another copy up to date", () => {
    const all = [primary, replica];
    expect(drbdActions(primary, all, true)).toEqual(["evict"]);
    expect(drbdActions(replica, all, true)).toEqual(["remove"]);
    expect(drbdActions(replica, all, false)).toEqual([]);
    const syncing = node({ ...replica, disk_state: "Inconsistent", sync_percent: 40 });
    expect(drbdActions(primary, [primary, syncing], true)).toEqual([]);
    expect(drbdActions(syncing, [primary, syncing], true)).toEqual(["remove"]);
    const holding = node({ ...replica, drbd_role: "Primary" });
    expect(drbdActions(holding, [holding, node({ drbd_role: "Secondary" })], true)).toEqual([
      "evict",
    ]);
  });

  it("say each machine's role, copy and space", () => {
    expect(roleLine(primary)).toMatch(/holds|tiene/i);
    expect(roleLine(node({ state: "leaving" }))).toMatch(/leaving|saliendo/i);
    expect(copyLine(node({ disk_state: "Inconsistent", sync_percent: 42.25 }))).toContain("42.3");
    expect(spaceLine(node({ fs_bytes: 2048, fs_free_bytes: 1024 }))).toMatch(/1\.0 KB.*2\.0 KB/);
    expect(spaceLine(node({}))).toBe("—");
  });

  it("warn of kernels without DRBD, a copy without quorum and a silent machine", () => {
    const view: LakeDrbd = {
      address: null,
      tiebreaker: true,
      nodes: [
        node({ kernels_without_drbd: ["6.8.0-99"], reported_at: 1000 }),
        node({ machine: "lake-2", quorum: false, reported_at: 1000 }),
      ],
    };
    const lines = warnings(view, 1000 * 1000 + 400 * 1000);
    expect(lines).toHaveLength(4);
    expect(lines[0]).toContain("6.8.0-99");
  });

  it("are asked again while a copy syncs", () => {
    expect(anySyncing({ address: null, tiebreaker: false, nodes: [primary] })).toBe(false);
    expect(
      anySyncing({ address: null, tiebreaker: true, nodes: [node({ sync_percent: 3 })] }),
    ).toBe(true);
  });

  it("take an address with its prefix", () => {
    expect(isFloatingAddress("10.0.0.50/24")).toBe(true);
    expect(isFloatingAddress("10.0.0.50")).toBe(false);
    expect(isFloatingAddress("10.0.0.256/24")).toBe(false);
    expect(isFloatingAddress("10.0.0.5/40")).toBe(false);
  });

  it("are read and changed through the API", async () => {
    const seen: Request[] = [];
    vi.stubGlobal("fetch", async (request: Request) => {
      seen.push(request);
      return request.method === "GET"
        ? json({ address: null, tiebreaker: false, nodes: [] })
        : new Response(null, { status: 204 });
    });
    const api = machinesApiWith(createApiClient({ baseUrl: "http://qd.test/api" }));
    expect((await api.lakeDrbd()).nodes).toEqual([]);
    await api.setLakeAddress("10.0.0.50/24");
    await api.drbdAct("lake-2", "remove");
    await api.drbdAct("lake-1", "evict");
    expect(seen.map((r) => `${r.method} ${new URL(r.url).pathname}`)).toEqual([
      "GET /api/lake/drbd",
      "PUT /api/lake/drbd/address",
      "POST /api/lake/drbd/nodes/lake-2/remove",
      "POST /api/lake/drbd/nodes/lake-1/evict",
    ]);
  });
});
