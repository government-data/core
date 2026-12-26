/**
 * Settings → Lake's move into pools and rebalance (core decision 0110):
 * what the cards say. A lake starts on one machine (and its DRBD copies),
 * grows its disk and, near the size Settings advises, moves once into a
 * pool of four machines of one disk each; after that it grows by pools of
 * four and may even them out with a rebalance.
 */

import { formatDateTime } from "@knime-orchestador/i18n";
import { t } from "./i18n";
import { bytes } from "./lakePools";
import type { LakeMove, LakeMoveView, LakeRebalance } from "./machinesApi";

/** A pool leaving the lake of pools. */
type Leaving = NonNullable<LakeMoveView["leaving"]>;

/** The machines a pool has (each with one disk). */
export const POOL_NODES = 4;

/** Where the lake stands with respect to the move. */
export type MoveStage = "none" | "moving" | "moved";

/** The move's stage: none (or aborted), under way, or moved (switched or done). */
export function moveStage(view?: LakeMoveView | null): MoveStage {
  const state = view?.move?.state;
  if (state === "switched" || state === "done") return "moved";
  if (state === "planned" || state === "replicating" || state === "frozen") return "moving";
  return "none";
}

/** Whether the move may still be given up. */
export function abortable(m?: LakeMove | null): boolean {
  return m?.state === "planned" || m?.state === "replicating" || m?.state === "frozen";
}

/** The advice on the lake's size: a warning once over the size advised. */
export function adviceLine(view: LakeMoveView): { text: string; warn: boolean } {
  const advise = bytes(view.advise_bytes);
  if (view.lake_bytes == null) {
    return { text: t("settings:lake.move.adviceUnknown", { advise }), warn: false };
  }
  const used = bytes(view.lake_bytes);
  return view.lake_bytes >= view.advise_bytes
    ? { text: t("settings:lake.move.adviceOver", { used, advise }), warn: true }
    : { text: t("settings:lake.move.adviceUnder", { used, advise }), warn: false };
}

/** The move's state, one line, with when it started or switched. */
export function moveLine(m: LakeMove): string {
  const at = (s?: number | null) => (s ? formatDateTime(s * 1000) : "");
  switch (m.state) {
    case "switched":
    case "done":
      return t(`settings:lake.move.state.${m.state}`, {
        pool: m.pool,
        at: at(m.switched_at ?? m.updated_at),
      });
    default:
      return t(`settings:lake.move.state.${m.state}`, { pool: m.pool, at: at(m.started_at) });
  }
}

/** The pool names a move is asked with: exactly four distinct names. */
export function moveNodesValid(nodes: string[]): boolean {
  return nodes.length === POOL_NODES && new Set(nodes).size === POOL_NODES;
}

/** A share 0–1 as whole percent. */
export function percent(share: number): string {
  return `${Math.round(share * 100)} %`;
}

/** The rebalance's state, one line. */
export function rebalanceLine(r: LakeRebalance): string {
  const spread = percent(r.spread);
  const threshold = percent(r.threshold);
  if (r.running) return t("settings:lake.rebalance.running", { spread });
  if (r.refusal) return t(`settings:lake.rebalance.refusal.${r.refusal}`, { spread, threshold });
  return t("settings:lake.rebalance.apart", { spread, threshold });
}

/** One pool of the lake in the rebalance card. */
export type RebalancePool = LakeRebalance["pools"][number];

/** What the card shows of one pool: its name, machines, space, and the rebalance's word. */
export interface RebalancePoolRow {
  title: string;
  machines: string;
  usage: string;
  /** What the rebalance says of it; absent before one was started. */
  moved?: string;
}

/**
 * Every pool of the lake as the rebalance card lists it, whether or not a
 * rebalance ever ran: with one pool too, so its machines show.
 */
export function rebalancePoolRows(r: LakeRebalance): RebalancePoolRow[] {
  return r.pools.map((p) => ({
    title: p.name ?? t("settings:lake.rebalance.poolIndex", { index: p.index + 1 }),
    machines: t("settings:lake.rebalance.machines", {
      count: p.nodes.length,
      nodes: p.nodes.join(", "),
    }),
    usage: t("settings:lake.rebalance.usage", {
      used: bytes(p.used_bytes),
      total: bytes(p.total_bytes),
      share: percent(p.used),
    }),
    moved: p.status == null ? undefined : rebalancePoolLine(p),
  }));
}

/** One pool's line in a rebalance: its status and what moved. */
export function rebalancePoolLine(p: RebalancePool): string {
  return t("settings:lake.rebalance.pool", {
    status: p.status ?? "",
    moved: t("settings:lake.counted.objectsMoved", {
      count: p.objects_moved,
      bytes: bytes(p.bytes_moved),
    }),
  });
}

/** A pool leaving: writes paused while its catalog is kept and made again. */
export function leavingLine(l: Leaving): string {
  const line = t(`settings:lake.move.leaving.${l.state}`, { pool: l.pool });
  return l.error ? `${line} ${t("settings:lake.move.error", { error: l.error })}` : line;
}
