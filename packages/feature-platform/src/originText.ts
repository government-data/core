import type { OriginBrief, ReleaseOrigin } from "./api";
import { tr } from "./i18n";

const AUTHS = ["roles-anywhere", "access-key", "mtls", "none"];
const REGISTRY_AUTHS = ["ecr", "basic", "mtls", "none"];

/** How the origin or its registry is read, in words; an unknown kind (a
 * later agent's) as it is. */
function kind(prefix: string, known: string[], value: string): string {
  return known.includes(value) ? tr(`platform:updates.${prefix}.${value}`) : value;
}

/** A release origin in words (never an ARN or a secret): its URL, how it is
 * read and its registry (sdk decision 0033); an older agent's by bucket,
 * region and registry. */
export function originText(o: OriginBrief): string {
  if (!o.url) {
    return tr("platform:updates.originAt", {
      bucket: o.bucket,
      region: o.region,
      registry: o.registry,
    });
  }
  const place = o.endpoint
    ? tr("platform:updates.originPlaceAt", { url: o.url, endpoint: o.endpoint })
    : o.region
      ? tr("platform:updates.originPlaceIn", { url: o.url, region: o.region })
      : o.url;
  return tr("platform:updates.originUrl", {
    place,
    auth: kind("originAuth", AUTHS, o.auth ?? ""),
    registry: o.registry,
    registryAuth: kind("registryAuth", REGISTRY_AUTHS, o.registry_auth ?? ""),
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
