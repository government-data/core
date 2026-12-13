import { t } from "@knime-orchestador/i18n";

/** Why a provider sign-in was refused, by the callback's `reason` (named only
 * to whoever the provider just authenticated, so it reveals no more than the
 * directory's refusals after a right password). Anything else: the generic
 * message. */
export function ssoFailureMessage(reason: string | undefined, minutes: string | undefined): string {
  switch (reason) {
    case "locked": {
      const count = Number.parseInt(minutes ?? "", 10);
      return Number.isFinite(count) && count > 0
        ? t("web:login.ssoLocked", { count })
        : t("web:login.ssoLockedNoTime");
    }
    case "email_unverified":
      return t("web:login.ssoEmailUnverified");
    case "no_account":
      return t("web:login.ssoNoAccount");
    case "pending":
      return t("web:login.ssoPending");
    case "declined":
      return t("web:login.ssoDeclined");
    default:
      return t("web:login.ssoFailed");
  }
}
