import { afterEach, describe, expect, it, vi } from "vitest";
import { createApiClient } from "@knime-orchestador/api-client";
import {
  anyRunning,
  bytes,
  decommissionLine,
  nodeNames,
  poolActions,
  poolStateLine,
  requestPoolJoin,
  usageLine,
} from "./lakePools";
import { machinesApiWith, type LakePool, type LakePoolLive } from "./machinesApi";

const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });

/** A client over a fetch that answers `answers` in turn and keeps each request. */
function client(...answers: Response[]) {
  const seen: Request[] = [];
  vi.stubGlobal("fetch", async (request: Request) => {
    seen.push(request);
    return answers.shift() ?? json({}, 500);
  });
  return { api: machinesApiWith(createApiClient({ baseUrl: "http://qd.test/api" })), seen };
}

const live = (given: Partial<LakePoolLive>): LakePoolLive => ({
  drives: 4,
  total_bytes: 4 * 1024 ** 3,
  free_bytes: 3 * 1024 ** 3,
  used_bytes: 1024 ** 3,
  decommission: "none",
  started_at: null,
  objects_moved: null,
  bytes_moved: null,
  objects_failed: null,
  bytes_failed: null,
  ...given,
});

const pool = (given: Partial<LakePool>): LakePool => ({
  name: "more",
  nodes: ["lake-2"],
  drives: 4,
  phase: "formed",
  waiting: null,
  waiting_nodes: [],
  formed_at: 1,
  decommission_started_at: null,
  removed_at: null,
  live: live({}),
  ...given,
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("a pool's row", () => {
  it("says its space and state", () => {
    expect(bytes(0)).toBe("0 B");
    expect(bytes(1536)).toBe("1.5 KB");
    expect(bytes(5 * 1024 ** 4)).toBe("5.0 TB");
    expect(usageLine(live({}))).toContain("1.0 GB");
    expect(usageLine(live({}))).toContain("25");
    expect(usageLine(null)).toBe("—");
    expect(poolStateLine(pool({ phase: "main" }))).not.toBe("");
    const waiting = pool({ phase: "waiting", waiting: "nodes", waiting_nodes: ["lake-3"] });
    expect(poolStateLine(waiting)).toContain("lake-3");
    const moving = live({ decommission: "running", objects_moved: 28, bytes_moved: 2048 });
    expect(decommissionLine(moving)).toContain("28");
    expect(decommissionLine(moving)).toContain("2.0 KB");
    expect(poolStateLine(pool({ phase: "decommissioning", live: moving }))).toContain("28");
    const one = live({ decommission: "running", objects_moved: 1, bytes_moved: 2048 });
    expect(decommissionLine(one)).toMatch(/\b1 (object|objeto) /);
    expect(decommissionLine(moving)).toMatch(/\b28 (objects|objetos) /);
  });

  it("offers what fits the pool's state, to whoever manages machines", () => {
    expect(poolActions(pool({}), true)).toEqual(["decommission"]);
    expect(poolActions(pool({}), false)).toEqual([]);
    expect(poolActions(pool({ phase: "main" }), true)).toEqual([]);
    expect(poolActions(pool({ phase: "removed", live: null }), true)).toEqual([]);
    expect(poolActions(pool({ phase: "waiting" }), true)).toEqual([]);
    const running = pool({ phase: "decommissioning", live: live({ decommission: "running" }) });
    expect(poolActions(running, true)).toEqual(["cancel"]);
    const failed = pool({ phase: "decommissioning", live: live({ decommission: "failed" }) });
    expect(poolActions(failed, true)).toEqual(["decommission", "cancel"]);
    const done = pool({ phase: "decommissioning", live: live({ decommission: "complete" }) });
    expect(poolActions(done, true)).toEqual(["remove"]);
    // The lake silent: a started decommission can still be canceled.
    expect(poolActions(pool({ phase: "decommissioning", live: null }), true)).toEqual(["cancel"]);
    expect(anyRunning([running, pool({})])).toBe(true);
    expect(anyRunning([done])).toBe(false);
  });
});

describe("adding a pool", () => {
  it("reads the machines' names however they are separated", () => {
    expect(nodeNames(" lake-2, lake-3\nlake-4  ")).toEqual(["lake-2", "lake-3", "lake-4"]);
    expect(nodeNames(" , ")).toEqual([]);
  });

  it("plans the pool with its first token and asks one per node", async () => {
    const answer = (node: string) =>
      json(
        {
          token: `t-${node}`,
          role: "lake",
          expires_at: 100,
          install: { command: `curl … ${node}` },
        },
        201,
      );
    const { api, seen } = client(answer("lake-3"), answer("lake-4"));
    const out = await requestPoolJoin(api, "more", ["lake-3", "lake-4"], true);
    expect(out.error).toBeUndefined();
    expect(out.joins.map((j) => j.node)).toEqual(["lake-3", "lake-4"]);
    expect(out.joins[0].outcome.kind).toBe("command");
    const bodies = await Promise.all(seen.map((r) => r.json()));
    expect(bodies[0]).toEqual({
      role: "lake",
      pool: "more",
      node: "lake-3",
      nodes: ["lake-3", "lake-4"],
    });
    expect(bodies[1]).toEqual({ role: "lake", pool: "more", node: "lake-4" });
    expect(seen.every((r) => r.method === "POST" && r.url.endsWith("/machines/join-tokens"))).toBe(
      true,
    );
  });

  it("keeps the commands already issued when a later node is refused", async () => {
    const ok = json({ token: "t", role: "lake", expires_at: 100, install: null }, 201);
    const refused = json({ code: "validation_failed", fields: { node: "not of the pool" } }, 422);
    const { api } = client(ok, refused);
    const out = await requestPoolJoin(api, "more", ["lake-3", "lake-4"], true);
    expect(out.joins).toHaveLength(1);
    expect(out.joins[0].outcome.kind).toBe("token");
    expect(out.error).toContain("not of the pool");
    const { api: first } = client(refused);
    await expect(requestPoolJoin(first, "more", ["lake-3"], true)).rejects.toThrow();
  });
});

describe("a pool's actions", () => {
  it("are posted to the pool's route with the CSRF header", async () => {
    vi.stubGlobal("document", { cookie: "csrf=abc" });
    const { api, seen } = client(
      json(live({ decommission: "running" })),
      new Response(null, { status: 204 }),
    );
    await api.poolAct("more", "decommission");
    await api.poolAct("more", "remove");
    expect(seen.map((r) => r.url.replace("http://qd.test/api", ""))).toEqual([
      "/lake/pools/more/decommission",
      "/lake/pools/more/remove",
    ]);
    expect(seen[0].headers.get("x-csrf-token")).toBe("abc");
  });
});
