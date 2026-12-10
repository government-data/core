import { describe, expect, it } from "vitest";
import { updateNotice } from "./updateNotice";

describe("updateNotice", () => {
  it("says that what runs during maintenance waits in the queue", () => {
    const n = updateNotice({ kind: "maintenance", reason: "updating to 1.3.0" });
    expect(n?.tone).toBe("info");
    expect(n?.text).toContain("queda en cola");
    expect(n?.link).toBe(false);
  });

  it("explains how a new version is installed according to the policy", () => {
    const text = (mode: "manual" | "approval" | "automatic", failed = false) =>
      updateNotice({ kind: "available", version: "1.3.0", mode, failed })?.text;
    expect(text("approval")).toContain("1.3.0");
    expect(text("automatic")).toContain("próxima ventana");
    expect(text("manual")).toContain("qd update");
    expect(text("automatic", true)).toContain("reintentar");
  });

  it("warns loudly about what went wrong", () => {
    expect(updateNotice({ kind: "critical" })?.tone).toBe("bad");
    const back = updateNotice({ kind: "rolled_back", version: "1.3.0", from: "1.2.0" });
    expect(back?.tone).toBe("warn");
    expect(back?.text).toContain("1.2.0");
  });

  it("says the installed version was withdrawn or lost its support, and where to go", () => {
    const withdrawn = updateNotice({
      kind: "unsupported",
      status: "withdrawn",
      version: "1.4.1",
      reason: "pierde filas",
      until: null,
      update_to: "1.4.2",
    });
    expect(withdrawn?.tone).toBe("bad");
    expect(withdrawn?.text).toContain("retirada");
    expect(withdrawn?.text).toContain("pierde filas");
    expect(withdrawn?.text).toContain("1.4.2");
    expect(withdrawn?.link).toBe(true);
    const old = updateNotice({
      kind: "unsupported",
      status: "unsupported",
      version: "1.3.0",
      reason: "",
      until: "2026-12-01",
      update_to: null,
    });
    expect(old?.tone).toBe("warn");
    expect(old?.text).toContain("2026-12-01");
    expect(old?.text).toContain("Aún no");
  });

  it("says an urgent version does not wait for the window", () => {
    const n = updateNotice({
      kind: "available",
      version: "1.4.2",
      mode: "automatic",
      failed: false,
      urgent: true,
    });
    expect(n?.text).toContain("sin esperar la ventana");
  });

  it("shows nothing without a notice", () => {
    expect(updateNotice(null)).toBeNull();
    expect(updateNotice(undefined)).toBeNull();
  });
});
