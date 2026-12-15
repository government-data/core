import { afterEach, describe, expect, it, vi } from "vitest";
import { createApiClient } from "@knime-orchestador/api-client";
import {
  abortable,
  adviceLine,
  moveLine,
  moveNodesValid,
  moveStage,
  rebalanceLine,
  rebalancePoolLine,
  rebalancePoolRows,
} from "./lakeMove";
import { machinesApiWith, type LakeMove, type LakeRebalance } from "./machinesApi";

const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });

const move = (state: string): LakeMove => ({
  pool: "pool-1",
  state,
  started_at: 1,
  updated_at: 2,
  frozen_at: null,
  switched_at: state === "switched" ? 3 : null,
  progress: null,
  error: null,
});

const TB = 1024 ** 4;

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("the move into pools", () => {
  it("follows the move's state", () => {
    expect(moveStage(undefined)).toBe("none");
    expect(moveStage({ advise_bytes: 4 * TB, move: move("aborted") })).toBe("none");
    for (const s of ["planned", "replicating", "frozen"]) {
      expect(moveStage({ advise_bytes: 4 * TB, move: move(s) })).toBe("moving");
      expect(abortable(move(s))).toBe(true);
    }
    for (const s of ["switched", "done"]) {
      expect(moveStage({ advise_bytes: 4 * TB, move: move(s) })).toBe("moved");
      expect(abortable(move(s))).toBe(false);
    }
    expect(moveLine(move("replicating"))).toContain("pool-1");
  });

  it("advises the move once the lake is over the size", () => {
    expect(adviceLine({ advise_bytes: 4 * TB, lake_bytes: TB }).warn).toBe(false);
    const over = adviceLine({ advise_bytes: 4 * TB, lake_bytes: 5 * TB });
    expect(over.warn).toBe(true);
    expect(over.text).toContain("5.0 TB");
    expect(adviceLine({ advise_bytes: 4 * TB, lake_bytes: null }).warn).toBe(false);
  });

  it("takes four distinct machines", () => {
    expect(moveNodesValid(["a1", "a2", "a3", "a4"])).toBe(true);
    expect(moveNodesValid(["a1", "a2", "a3"])).toBe(false);
    expect(moveNodesValid(["a1", "a1", "a3", "a4"])).toBe(false);
  });

  it("asks the move with its pool and nodes", async () => {
    const seen: Request[] = [];
    vi.stubGlobal("fetch", async (request: Request) => {
      seen.push(request);
      return json(move("planned"), 201);
    });
    const api = machinesApiWith(createApiClient({ baseUrl: "http://qd.test/api" }));
    await api.startMove("pool-1", ["lake-p1", "lake-p2", "lake-p3", "lake-p4"]);
    expect(seen[0]?.url).toBe("http://qd.test/api/lake/move");
    expect(await seen[0]?.json()).toEqual({
      pool: "pool-1",
      nodes: ["lake-p1", "lake-p2", "lake-p3", "lake-p4"],
    });
  });
});

describe("the rebalance", () => {
  const r = (given: Partial<LakeRebalance>): LakeRebalance => ({
    started: false,
    running: false,
    spread: 0.4,
    threshold: 0.1,
    refusal: null,
    pools: [],
    ...given,
  });

  const pool = (index: number, status: string | null = null): LakeRebalance["pools"][number] => ({
    index,
    name: `pool-${index + 1}`,
    nodes: [1, 2, 3, 4].map((n) => `lake-${index === 0 ? "p" : "q"}${n}`),
    total_bytes: 4096,
    used_bytes: 1024,
    used: 0.25,
    decommission: "none",
    status,
    objects_moved: status ? 7 : 0,
    bytes_moved: status ? 2048 : 0,
  });

  it("says why it waits, or that it may start", () => {
    expect(rebalanceLine(r({}))).toContain("40 %");
    expect(rebalanceLine(r({ refusal: "even", spread: 0.05 }))).toContain("5 %");
    expect(rebalanceLine(r({ running: true }))).toContain("40 %");
    expect(rebalancePoolLine(pool(1, "Started"))).toContain("2.0 KB");
  });

  it("lists one pool with its machines though nothing rebalances", () => {
    const rows = rebalancePoolRows(r({ refusal: "one_pool", spread: 0, pools: [pool(0)] }));
    expect(rows).toHaveLength(1);
    expect(rows[0].title).toBe("pool-1");
    expect(rows[0].machines).toContain("lake-p1, lake-p2, lake-p3, lake-p4");
    expect(rows[0].usage).toContain("25 %");
    expect(rows[0].usage).toContain("1.0 KB");
    expect(rows[0].moved).toBeUndefined();
    expect(rebalanceLine(r({ refusal: "one_pool", spread: 0 }))).not.toBe("");
  });

  it("lists two pools before a rebalance, then what each moved", () => {
    const before = rebalancePoolRows(r({ pools: [pool(0), pool(1)] }));
    expect(before.map((p) => p.moved)).toEqual([undefined, undefined]);
    const running = rebalancePoolRows(
      r({ started: true, running: true, pools: [pool(0, "Started"), pool(1, "Started")] }),
    );
    expect(running[1].moved).toContain("Started");
    expect(running[1].moved).toContain("7");
    const unnamed = rebalancePoolRows(r({ pools: [{ ...pool(1), name: null }] }));
    expect(unnamed[0].title).toContain("2");
  });
});

describe("a pool leaving", () => {
  it("says writes pause, and the last error", async () => {
    const { leavingLine } = await import("./lakeMove");
    const l = { pool: "pool-2", state: "kept", paused_at: 1, error: null };
    expect(leavingLine(l)).toContain("pool-2");
    expect(leavingLine({ ...l, error: "no connection" })).toContain("no connection");
  });
});
