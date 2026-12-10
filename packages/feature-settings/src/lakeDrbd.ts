/**
 * Settings → Lake's copies (core decision 0109): the lake's one disk under
 * DRBD, one copy per lake machine, the master as the tiebreaker once two
 * copies are in the lake. What each machine's row says and what a person
 * may do to it: switch the lake away from the machine holding it, remove a
 * replica. The API refuses what the page would not offer.
 */

import { bytes } from "./lakePools";
import { t } from "./i18n";
import type { LakeDrbd, LakeDrbdNode } from "./machinesApi";

/** What a person can do to a machine of the lake. */
export type DrbdAction = "evict" | "remove";

/** Whether another active machine than `node` has an up-to-date copy. */
function anotherUpToDate(node: LakeDrbdNode, all: LakeDrbdNode[]): boolean {
  return all.some(
    (n) => n.machine !== node.machine && n.state === "active" && n.disk_state === "UpToDate",
  );
}

/** The actions a person who manages machines may take on `node`. */
export function drbdActions(
  node: LakeDrbdNode,
  all: LakeDrbdNode[],
  manages: boolean,
): DrbdAction[] {
  if (!manages || node.state !== "active" || !anotherUpToDate(node, all)) return [];
  const actions: DrbdAction[] = [];
  if (node.drbd_role === "Primary" && !node.evict) actions.push("evict");
  if (node.role === "lake-replica" && node.drbd_role !== "Primary") actions.push("remove");
  return actions;
}

/** The machine's place in the lake, one short line. */
export function roleLine(node: LakeDrbdNode): string {
  if (node.state === "leaving") return t("settings:lake.drbd.role.leaving");
  if (node.state === "left") return t("settings:lake.drbd.role.left");
  if (node.evict) return t("settings:lake.drbd.role.switching");
  switch (node.drbd_role) {
    case "Primary":
      return t("settings:lake.drbd.role.primary");
    case "Secondary":
      return t("settings:lake.drbd.role.secondary");
    default:
      return t("settings:lake.drbd.role.down");
  }
}

/** Its copy: up to date, syncing (with how far), or what DRBD says. */
export function copyLine(node: LakeDrbdNode): string {
  if (node.sync_percent !== null && node.sync_percent !== undefined) {
    return t("settings:lake.drbd.copy.syncing", { percent: node.sync_percent.toFixed(1) });
  }
  switch (node.disk_state) {
    case "UpToDate":
      return t("settings:lake.drbd.copy.upToDate");
    case "Inconsistent":
      return t("settings:lake.drbd.copy.inconsistent");
    case "Outdated":
      return t("settings:lake.drbd.copy.outdated");
    case null:
    case undefined:
      return t("settings:lake.drbd.copy.unknown");
    default:
      return node.disk_state;
  }
}

/** Its disk and, on the machine holding the lake, the space used. */
export function spaceLine(node: LakeDrbdNode): string {
  if (node.fs_bytes && node.fs_free_bytes !== null && node.fs_free_bytes !== undefined) {
    return t("settings:lake.drbd.space.used", {
      used: bytes(node.fs_bytes - node.fs_free_bytes),
      size: bytes(node.fs_bytes),
    });
  }
  return node.disk_bytes
    ? t("settings:lake.drbd.space.disk", { size: bytes(node.disk_bytes) })
    : "—";
}

/** Warnings worth a line of their own: a copy without quorum, kernels
 *  without DRBD, a machine silent for more than five minutes. */
export function warnings(view: LakeDrbd, now: number = Date.now()): string[] {
  const out: string[] = [];
  for (const n of view.nodes) {
    if (n.state !== "active") continue;
    if (n.kernels_without_drbd.length > 0) {
      out.push(
        t("settings:lake.drbd.warn.kernels", {
          machine: n.machine,
          kernels: n.kernels_without_drbd.join(", "),
        }),
      );
    }
    if (n.quorum === false && view.tiebreaker) {
      out.push(t("settings:lake.drbd.warn.quorum", { machine: n.machine }));
    }
    if (n.reported_at && now / 1000 - n.reported_at > 300) {
      out.push(t("settings:lake.drbd.warn.silent", { machine: n.machine }));
    }
  }
  if (view.nodes.filter((n) => n.state === "active").length >= 2 && !view.tiebreaker) {
    out.push(t("settings:lake.drbd.warn.noTiebreaker"));
  }
  return out;
}

/** Whether any copy is syncing (the card asks again meanwhile). */
export function anySyncing(view?: LakeDrbd): boolean {
  return (view?.nodes ?? []).some(
    (n) => n.state === "leaving" || (n.sync_percent !== null && n.sync_percent !== undefined),
  );
}

/** An IPv4 address with its prefix, as the API takes it (8–32). */
export function isFloatingAddress(text: string): boolean {
  const m = /^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})\/(\d{1,2})$/.exec(text.trim());
  if (!m) return false;
  const octets = m.slice(1, 5).map(Number);
  const prefix = Number(m[5]);
  return octets.every((o) => o <= 255) && prefix >= 8 && prefix <= 32;
}

/** The line left once an action is done. */
export function drbdDone(action: DrbdAction, machine: string): string {
  return t(`settings:lake.drbd.done.${action}`, { machine });
}
