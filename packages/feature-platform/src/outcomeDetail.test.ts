import { describe, expect, it } from "vitest";
import { splitDetail } from "./outcomeDetail";

describe("an update outcome's detail", () => {
  it("is its cause alone when no container's lines follow", () => {
    expect(splitDetail("updated from 1.4.16 to 1.4.17")).toEqual({
      cause: "updated from 1.4.16 to 1.4.17",
      lines: "",
    });
  });

  it("keeps the failing containers' lines apart from the cause", () => {
    const detail =
      "could not apply: core: container core-postgres-1 exited (1). It went back to 1.4.16.\n\n" +
      "Last lines of core-postgres-1 (restarting):\nFATAL:  database files are incompatible\n\n" +
      "Last lines of lake-rustfs-gate-1 (running, unhealthy) on lake-1:\nrefused";
    const { cause, lines } = splitDetail(detail);
    expect(cause).toBe(
      "could not apply: core: container core-postgres-1 exited (1). It went back to 1.4.16.",
    );
    expect(lines.split("\n")[0]).toBe("Last lines of core-postgres-1 (restarting):");
    expect(lines.endsWith("on lake-1:\nrefused")).toBe(true);
  });
});
