/**
 * Settings → Lake's copies (core decision 0109): the lake's one disk under
 * DRBD, one copy per lake machine, the master as the tiebreaker once two
 * copies are in the lake. What each machine's row says and what a person
 * may do to it: switch the lake away from the machine holding it, take any
 * of its machines out of it (the first one included). A machine silent for
 * more than three minutes (`stale`) is shown as unknown with the time of its
 * last word, never as what it said then. The API refuses what the page would
 * not offer.
 */

import { bytes } from "./lakePools";
import { t } from "./i18n";
import type { LakeDrbd, LakeDrbdNode } from "./machinesApi";

/** Whether `node`'s copy is being written now (it is the sync's target):
 *  not whole yet, with how far it came. */
export function syncing(node: LakeDrbdNode): boolean {
  return (
    !node.stale &&
    node.disk_state !== "UpToDate" &&
    node.sync_percent !== null &&
    node.sync_percent !== undefined
  );
}

/** Whether `node`'s copy is not whole: being written, or stopped before
 *  the end (`Inconsistent`). Taking it out of the lake gives up that copy:
 *  the lake loses nothing, since it never served from it. */
export function incomplete(node: LakeDrbdNode): boolean {
  return !silent(node) && (syncing(node) || node.disk_state === "Inconsistent");
}

/** What a person can do to a machine of the lake. */
export type DrbdAction = "evict" | "remove";

/** Whether the machine has not said anything for more than three minutes,
 *  or never: what it is now is not known. */
export function silent(node: LakeDrbdNode): boolean {
  return node.stale || node.reported_at === null || node.reported_at === undefined;
}

/** Whether another active machine than `node` has an up-to-date copy (a
 *  silent machine's copy is unknown: the API says none). */
function anotherUpToDate(node: LakeDrbdNode, all: LakeDrbdNode[]): boolean {
  return all.some(
    (n) => n.machine !== node.machine && n.state === "active" && n.disk_state === "UpToDate",
  );
}

/** Whether another active machine than `node` holds the lake, up to date. */
function anotherHolds(node: LakeDrbdNode, all: LakeDrbdNode[]): boolean {
  return all.some(
    (n) =>
      n.machine !== node.machine &&
      n.state === "active" &&
      n.drbd_role === "Primary" &&
      n.disk_state === "UpToDate",
  );
}

/** The actions a person who manages machines may take on `node`: a switch
 *  away from the machine holding the lake while another copy is up to date;
 *  taking a machine out of the lake (the first one or a replica) when it is
 *  a secondary beside a copy up to date, or, silent, while another machine
 *  holds the lake up to date. A copy still being written may be taken out
 *  (as the API allows: it holds nothing the lake needs), to give up a
 *  replica being added; its confirmation says so ([`incomplete`]). */
export function drbdActions(
  node: LakeDrbdNode,
  all: LakeDrbdNode[],
  manages: boolean,
): DrbdAction[] {
  if (!manages || node.state !== "active") return [];
  const actions: DrbdAction[] = [];
  if (silent(node)) {
    if (anotherHolds(node, all)) actions.push("remove");
    return actions;
  }
  if (!anotherUpToDate(node, all)) return [];
  if (node.drbd_role === "Primary" && !node.evict) actions.push("evict");
  if (node.drbd_role !== "Primary") actions.push("remove");
  return actions;
}

/** When the machine last said something, as the person's clock reads it. */
export function saidAt(node: LakeDrbdNode): string {
  return node.reported_at ? new Date(node.reported_at * 1000).toLocaleString() : "—";
}

function roleWord(role: string | null | undefined): string {
  switch (role) {
    case "Primary":
      return t("settings:lake.drbd.role.primary");
    case "Secondary":
      return t("settings:lake.drbd.role.secondary");
    default:
      return t("settings:lake.drbd.role.down");
  }
}

/** The machine's place in the lake, one short line. */
export function roleLine(node: LakeDrbdNode): string {
  if (node.state === "leaving") return t("settings:lake.drbd.role.leaving");
  if (node.state === "left") return t("settings:lake.drbd.role.left");
  if (node.stale) {
    return node.last_drbd_role
      ? t("settings:lake.drbd.role.silentWas", {
          time: saidAt(node),
          was: roleWord(node.last_drbd_role),
        })
      : t("settings:lake.drbd.role.silent", { time: saidAt(node) });
  }
  if (node.evict) return t("settings:lake.drbd.role.switching");
  // An update's rollback point (2026-12-13): the copy kept apart, or the
  // lake being put back from it.
  if (node.rollback === "aside" || node.rollback === "apart") {
    return t("settings:lake.drbd.role.keptApart");
  }
  if (node.rollback) return t("settings:lake.drbd.role.puttingBack");
  return roleWord(node.drbd_role);
}

function diskWord(state: string | null | undefined): string {
  switch (state) {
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
      return state;
  }
}

/** Its copy: up to date, syncing (with how far), or what DRBD says. */
export function copyLine(node: LakeDrbdNode): string {
  if (node.stale) {
    return t("settings:lake.drbd.copy.silent", { was: diskWord(node.last_disk_state) });
  }
  // The copy a sync comes from is whole: only the copy being written says
  // how far it came (the API gives the percent on that side alone).
  if (node.disk_state === "UpToDate") return diskWord(node.disk_state);
  if (syncing(node)) {
    return t("settings:lake.drbd.copy.syncing", { percent: (node.sync_percent ?? 0).toFixed(1) });
  }
  return diskWord(node.disk_state);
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
 *  without DRBD, a machine silent for more than three minutes, a promotion
 *  a person made by hand without the master. */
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
    if (n.stale || (n.reported_at && now / 1000 - n.reported_at > 180)) {
      out.push(t("settings:lake.drbd.warn.silent", { machine: n.machine, time: saidAt(n) }));
    }
    const promoted = n.manual_promotion as { at?: string; forced?: boolean } | null | undefined;
    if (promoted?.at) {
      const key = promoted.forced ? "manualPromotionForced" : "manualPromotion";
      out.push(t(`settings:lake.drbd.warn.${key}`, { machine: n.machine, at: promoted.at }));
    }
  }
  if (view.nodes.filter((n) => n.state === "active").length >= 2 && !view.tiebreaker) {
    out.push(t("settings:lake.drbd.warn.noTiebreaker"));
  }
  return out;
}

/** Whether any copy is syncing (the card asks again meanwhile). */
export function anySyncing(view?: LakeDrbd): boolean {
  return (view?.nodes ?? []).some((n) => n.state === "leaving" || syncing(n));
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
export function drbdDone(action: DrbdAction, node: LakeDrbdNode): string {
  const key = action === "remove" && silent(node) ? "removeSilent" : action;
  return t(`settings:lake.drbd.done.${key}`, { machine: node.machine });
}

function removeKey(node: LakeDrbdNode): string {
  if (silent(node)) return "removeSilentBody";
  return incomplete(node) ? "removeIncompleteBody" : "removeBody";
}

/** The confirmation's text for `action` on `node`: taking out a copy not
 *  whole yet says so (it stops the copy being made; it gives up no data). */
export function drbdConfirmBody(action: DrbdAction, node: LakeDrbdNode): string {
  const key = action === "remove" ? removeKey(node) : `${action}Body`;
  const percent =
    node.sync_percent !== null && node.sync_percent !== undefined
      ? node.sync_percent.toFixed(1)
      : "—";
  return t(`settings:lake.drbd.confirm.${key}`, {
    machine: node.machine,
    time: saidAt(node),
    percent,
  });
}

/** How a state reads at a glance: the badge's colour. */
export type Tone = "ok" | "accent" | "warn" | "danger" | "muted";

/** The tone of {@link roleLine}: the machine holding the lake stands out, a
 *  silent, leaving, switching or rolled-back one warns, one DRBD does not
 *  run on is wrong. */
export function roleTone(node: LakeDrbdNode): Tone {
  if (node.state !== "active" || node.stale || node.evict || node.rollback) return "warn";
  if (node.drbd_role === "Primary") return "accent";
  if (node.drbd_role === "Secondary") return "muted";
  return "danger";
}

/** The tone of {@link copyLine}: up to date is good, a sync or a silent
 *  machine warns, an inconsistent or outdated copy is wrong. */
export function copyTone(node: LakeDrbdNode): Tone {
  if (node.stale) return "warn";
  if (node.disk_state === "UpToDate") return "ok";
  if (syncing(node)) return "warn";
  if (node.disk_state === "Inconsistent" || node.disk_state === "Outdated") return "danger";
  return "muted";
}
