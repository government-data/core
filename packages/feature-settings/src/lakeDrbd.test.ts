import { afterEach, describe, expect, it, vi } from "vitest";
import { createApiClient } from "@knime-orchestador/api-client";
import {
  anySyncing,
  copyLine,
  copyTone,
  drbdActions,
  drbdConfirmBody,
  incomplete,
  isFloatingAddress,
  roleLine,
  roleTone,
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
  reported_at: 1000,
  stale: false,
  last_drbd_role: null,
  last_disk_state: null,
  manual_promotion: null,
  rollback: null,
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
});

describe("the lake's copies, a machine lost or promoted by hand", () => {
  it("offer to take the first machine out once another one holds the lake", () => {
    const first = node({ machine: "lake-1", drbd_role: "Secondary" });
    const holder = node({ machine: "lake-2", role: "lake-replica", drbd_role: "Primary" });
    expect(drbdActions(first, [first, holder], true)).toEqual(["remove"]);
    expect(drbdActions(holder, [first, holder], true)).toEqual(["evict"]);
  });

  it("show a silent machine as unknown and take it out only beside a holder up to date", () => {
    const lost = node({
      machine: "lake-1",
      drbd_role: null,
      disk_state: null,
      quorum: null,
      stale: true,
      last_drbd_role: "Primary",
      last_disk_state: "UpToDate",
    });
    const waiting = node({ machine: "lake-2", role: "lake-replica", drbd_role: "Secondary" });
    expect(drbdActions(lost, [lost, waiting], true)).toEqual([]);
    expect(drbdActions(waiting, [lost, waiting], true)).toEqual([]);
    const holder = node({ ...waiting, drbd_role: "Primary" });
    expect(drbdActions(lost, [lost, holder], true)).toEqual(["remove"]);
    expect(roleLine(lost)).toMatch(/since|desde/i);
    expect(roleLine(lost)).toMatch(/holds|tiene/i);
    expect(copyLine(lost)).toMatch(/unknown|desconocida/i);
    const lines = warnings({ address: null, tiebreaker: true, nodes: [lost, holder] }, 1000 * 1000);
    expect(lines.some((l) => l.includes("lake-1"))).toBe(true);
  });

  it("say a copy is kept apart or being put back for an update", () => {
    const apart = node({ machine: "lake-2", disk_state: "Outdated", rollback: "apart" });
    expect(roleLine(apart)).toMatch(/apart|aparte/i);
    expect(roleLine(node({ rollback: "take" }))).toMatch(/back|devolviendo/i);
    expect(roleLine(node({ rollback: null }))).toMatch(/copy|copia/i);
  });

  it("warn of a promotion made by hand", () => {
    const promoted = node({
      machine: "lake-2",
      drbd_role: "Primary",
      manual_promotion: { at: "2026-12-11T10:00:00Z", forced: true },
    });
    const lines = warnings({ address: null, tiebreaker: false, nodes: [promoted] }, 1000 * 1000);
    expect(lines).toHaveLength(1);
    expect(lines[0]).toContain("2026-12-11T10:00:00Z");
  });
});

describe("the lake's copies, as shown", () => {
  const primary = node({ machine: "lake-1", drbd_role: "Primary" });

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
      anySyncing({
        address: null,
        tiebreaker: true,
        nodes: [node({ disk_state: "Inconsistent", sync_percent: 3 })],
      }),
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

describe("the lake's copies during a sync", () => {
  it("say up to date on the copy a sync comes from, the percent on the one written", () => {
    const holder = node({ machine: "lake-2", drbd_role: "Primary", sync_percent: 52.9 });
    const target = node({
      machine: "lake-1",
      disk_state: "Inconsistent",
      sync_percent: 29.6,
    });
    expect(copyLine(holder)).not.toContain("52");
    expect(copyLine(holder)).toBe(copyLine(node({})));
    expect(copyLine(target)).toContain("29.6");
    expect(anySyncing({ address: null, tiebreaker: true, nodes: [holder, target] })).toBe(true);
    expect(anySyncing({ address: null, tiebreaker: true, nodes: [holder] })).toBe(false);
  });

  it("offer to take out a copy not complete yet, saying it gives up no data", () => {
    const holder = node({ machine: "lake-2", drbd_role: "Primary" });
    const target = node({ machine: "lake-1", disk_state: "Inconsistent", sync_percent: 29.6 });
    expect(incomplete(target)).toBe(true);
    expect(incomplete(holder)).toBe(false);
    expect(drbdActions(target, [holder, target], true)).toEqual(["remove"]);
    const body = drbdConfirmBody("remove", target);
    expect(body).toContain("29.6");
    expect(body).not.toBe(drbdConfirmBody("remove", node({ machine: "lake-1" })));
  });
});

describe("the copies' badges", () => {
  it("shows the holder, a replica, a silent and a switching machine apart", () => {
    expect(roleTone(node({ drbd_role: "Primary" }))).toBe("accent");
    expect(roleTone(node({}))).toBe("muted");
    expect(roleTone(node({ drbd_role: null }))).toBe("danger");
    expect(roleTone(node({ drbd_role: "Primary", stale: true }))).toBe("warn");
    expect(roleTone(node({ drbd_role: "Primary", evict: true }))).toBe("warn");
    expect(roleTone(node({ state: "leaving" }))).toBe("warn");
  });

  it("marks a copy up to date, syncing, silent or broken", () => {
    expect(copyTone(node({}))).toBe("ok");
    expect(copyTone(node({ disk_state: "Inconsistent", sync_percent: 40, peers: [] }))).not.toBe(
      "ok",
    );
    expect(copyTone(node({ stale: true }))).toBe("warn");
    expect(copyTone(node({ disk_state: "Outdated" }))).toBe("danger");
    expect(copyTone(node({ disk_state: "Diskless" }))).toBe("muted");
  });
});
