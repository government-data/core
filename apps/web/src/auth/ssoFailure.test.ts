import { beforeAll, describe, expect, it } from "vitest";
import { registerLocales, setLang } from "@knime-orchestador/i18n";
import en from "../locales/en.json";
import es from "../locales/es.json";
import { ssoFailureMessage } from "./ssoFailure";

describe("a refused provider sign-in", () => {
  beforeAll(() => {
    registerLocales("web", { es, en });
  });

  it("names the lock and the minutes it still lasts, in each language", () => {
    setLang("es");
    expect(ssoFailureMessage("locked", "1")).toContain("Esperar 1 minuto ");
    expect(ssoFailureMessage("locked", "14")).toContain("Esperar 14 minutos ");
    expect(ssoFailureMessage("locked", "x")).toContain("unos minutos");
    setLang("en");
    expect(ssoFailureMessage("locked", "14")).toContain("Wait 14 minutes ");
  });

  it("says why for each reason the server names, and the generic text otherwise", () => {
    setLang("es");
    const generic = ssoFailureMessage(undefined, undefined);
    const reasons = ["email_unverified", "no_account", "pending", "declined"];
    const texts = reasons.map((r) => ssoFailureMessage(r, undefined));
    expect(new Set([generic, ...texts]).size).toBe(reasons.length + 1);
    expect(ssoFailureMessage("<script>", undefined)).toBe(generic);
  });
});
