import type { UpdateSupport } from "./api";
import { tr } from "./i18n";

/** What the release's index says of the installed version, in words. */
export function supportText(s: UpdateSupport): string {
  switch (s.status) {
    case "withdrawn":
      return tr("platform:updates.withdrawnBy", {
        reason: s.reason.trim() || tr("platform:updates.noReason"),
      });
    case "unsupported":
      return tr("platform:updates.unsupportedSince", { until: s.until ?? "—" });
    default:
      return s.until
        ? tr("platform:updates.supportedUntil", { until: s.until })
        : tr("platform:updates.supported");
  }
}

/** Where to go from a withdrawn or unsupported version, in words. */
export function supportAdvice(s: UpdateSupport): string {
  return s.update_to
    ? tr("platform:updates.updateTo", { version: s.update_to })
    : tr("platform:updates.noneOffered");
}
