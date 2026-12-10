import type { OriginBrief, ReleaseOrigin } from "./api";
import { tr } from "./i18n";

/** A release origin in words: its bucket, region and registry (never an ARN). */
export function originText(o: OriginBrief): string {
  return tr("platform:updates.originAt", {
    bucket: o.bucket,
    region: o.region,
    registry: o.registry,
  });
}

/** The last move taken, in words; empty without one. */
export function movedText(o: ReleaseOrigin): string {
  const m = o.moved;
  if (!m) return "";
  const how =
    m.how === "announced"
      ? tr("platform:updates.originHowAnnounced")
      : m.how === "reverted"
        ? tr("platform:updates.originHowReverted")
        : tr("platform:updates.originHowByHand");
  return tr("platform:updates.originMoved", { how, at: m.at, from: originText(m.from) });
}

/** The notice of a move: a failed one warns (the current origin kept), a
 * pending one informs; null without either. */
export function originNotice(
  o: ReleaseOrigin | null | undefined,
): { tone: "warn" | "info"; text: string } | null {
  if (!o) return null;
  if (o.failed) {
    return {
      tone: "warn",
      text: tr("platform:updates.originFailed", {
        to: originText(o.failed.to),
        at: o.failed.at,
        reason: o.failed.reason || tr("platform:updates.noReason"),
      }),
    };
  }
  if (o.pending) {
    const note = o.pending.note.trim();
    return {
      tone: "info",
      text:
        tr("platform:updates.originPending", { to: originText(o.pending.to) }) +
        (note ? ` (${note})` : ""),
    };
  }
  return null;
}
