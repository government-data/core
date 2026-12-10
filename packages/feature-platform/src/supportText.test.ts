import { describe, expect, it } from "vitest";
import { supportAdvice, supportText } from "./supportText";

describe("supportText", () => {
  it("says whether the installed version is supported, withdrawn or past its support", () => {
    const s = (status: "supported" | "unsupported" | "withdrawn", until: string | null = null) => ({
      status,
      until,
      reason: status === "withdrawn" ? "pierde filas" : "",
      update_to: null,
    });
    expect(supportText(s("supported"))).toBe("Con soporte");
    expect(supportText(s("supported", "2027-06-30"))).toContain("2027-06-30");
    expect(supportText(s("unsupported", "2026-12-01"))).toContain("Sin soporte");
    expect(supportText(s("withdrawn"))).toContain("pierde filas");
    expect(supportText({ ...s("withdrawn"), reason: " " })).toContain("sin motivo");
    expect(supportAdvice(s("withdrawn"))).toContain("Aún no");
    expect(supportAdvice({ ...s("withdrawn"), update_to: "1.4.2" })).toContain("1.4.2");
  });
});
