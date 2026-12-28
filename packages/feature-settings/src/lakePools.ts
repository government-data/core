/**
 * Settings → Lake's pools (core decision 0108): what each pool's row says,
 * what a person may do to it, and adding a pool, whose join commands are
 * secrets: whoever calls {@link requestPoolJoin} keeps them in the
 * component's state alone and drops them when the panel closes.
 */

import { t } from "./i18n";
import { joinOutcome, type JoinOutcome } from "./joinRequest";
import type { LakePool, LakePoolLive, MachinesApi, PoolAction } from "./machinesApi";

/** A byte count as the person reads it: B, KB, MB, GB, TB (powers of 1024). */
export function bytes(n: number): string {
  const units = ["B", "KB", "MB", "GB", "TB", "PB"];
  let value = n;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  const shown = unit === 0 || value >= 100 ? Math.round(value).toString() : value.toFixed(1);
  return `${shown} ${units[unit]}`;
}

/** The pool's state, one short line. */
export function poolStateLine(pool: LakePool): string {
  switch (pool.phase) {
    case "waiting":
      return pool.waiting === "nodes"
        ? t("settings:lake.pools.phase.waitingNodes", { nodes: pool.waiting_nodes.join(", ") })
        : t(`settings:lake.pools.phase.waiting_${pool.waiting ?? "nodes"}`);
    case "decommissioning":
      return decommissionLine(pool.live ?? undefined);
    default:
      return t(`settings:lake.pools.phase.${pool.phase}`);
  }
}

/** How far a decommission went, as the lake says it. */
export function decommissionLine(live?: LakePoolLive): string {
  if (!live) return t("settings:lake.pools.decommission.unknown");
  const count = live.objects_moved ?? 0;
  const size = bytes(live.bytes_moved ?? 0);
  const moved = {
    moved: t("settings:lake.counted.objectsMoved", { count, bytes: size }),
    objects: t("settings:lake.counted.objects", { count, bytes: size }),
    failed: t("settings:lake.counted.failed", { count: live.objects_failed ?? 0 }),
  };
  switch (live.decommission) {
    case "running":
      return t("settings:lake.pools.decommission.running", moved);
    case "complete":
      return t("settings:lake.pools.decommission.complete", moved);
    case "failed":
      return t("settings:lake.pools.decommission.failed", moved);
    case "canceled":
      return t("settings:lake.pools.decommission.canceled", moved);
    default:
      return t("settings:lake.pools.decommission.none");
  }
}

/** The space line: used of total, raw, as the lake measures it. */
export function usageLine(live?: LakePoolLive | null): string {
  if (!live) return "—";
  const share = live.total_bytes > 0 ? Math.round((100 * live.used_bytes) / live.total_bytes) : 0;
  return t("settings:lake.pools.usage", {
    used: bytes(live.used_bytes),
    total: bytes(live.total_bytes),
    share,
  });
}

/**
 * What a person may do to a pool: start a formed pool's decommission;
 * cancel one that runs (or failed); take it out once the lake says it is
 * complete. Nothing to the main pool, a waiting or removed one, nor
 * without `admin:ManageMachines`.
 */
export function poolActions(pool: LakePool, manages: boolean): PoolAction[] {
  if (!manages) return [];
  const state = pool.live?.decommission;
  switch (pool.phase) {
    case "formed":
      return state === "complete" ? ["remove"] : ["decommission"];
    case "decommissioning":
      if (state === "complete") return ["remove"];
      if (state === "failed" || state === "canceled") return ["decommission", "cancel"];
      return ["cancel"];
    default:
      return [];
  }
}

/** Whether the page asks the lake again by itself: a decommission runs. */
export function anyRunning(pools: LakePool[]): boolean {
  return pools.some((p) => p.live?.decommission === "running");
}

/** The names a person wrote, one per line or separated by commas or spaces. */
export function nodeNames(text: string): string[] {
  return text
    .split(/[\s,]+/)
    .map((n) => n.trim())
    .filter((n) => n.length > 0);
}

/** One node's join command (or token), shown once. */
export type PoolJoin = { node: string; outcome: JoinOutcome };

/** The commands issued, and why the rest were not, if a node was refused. */
export type PoolJoins = { joins: PoolJoin[]; error?: string };

/**
 * A join token for each node of the pool `name`: the first planning it
 * with `nodes` when `plan` (a pool already planned keeps its own), the
 * others for their node alone. A refusal stops there, keeping the ones
 * already issued (each works once and expires): they are shown with it.
 */
export async function requestPoolJoin(
  api: MachinesApi,
  name: string,
  nodes: string[],
  plan: boolean,
): Promise<PoolJoins> {
  const joins: PoolJoin[] = [];
  for (const [i, node] of nodes.entries()) {
    try {
      const answer = await api.issuePoolToken(name, node, plan && i === 0 ? nodes : undefined);
      joins.push({ node, outcome: joinOutcome(answer) });
    } catch (e) {
      if (joins.length === 0) throw e;
      return { joins, error: e instanceof Error ? e.message : String(e) };
    }
  }
  return { joins };
}

/** What a done action says. */
export function poolDone(action: PoolAction, name: string): string {
  return t(`settings:lake.pools.done.${action}`, { name });
}
