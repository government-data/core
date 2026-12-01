import { describe, expect, it } from "vitest";
import { zoneList } from "./timezones";

describe("the time zone list", () => {
  it("groups the zones by region, sorted", () => {
    const list = zoneList(
      ["Europe/Madrid", "America/Bogota", "America/Argentina/Salta", "Africa/Lagos"],
      "UTC",
    );
    expect(list.groups).toEqual([
      { region: "Africa", zones: ["Africa/Lagos"] },
      { region: "America", zones: ["America/Argentina/Salta", "America/Bogota"] },
      { region: "Europe", zones: ["Europe/Madrid"] },
    ]);
  });

  it("puts UTC first even when the browser leaves it out", () => {
    expect(zoneList(["Europe/Madrid"], "Europe/Madrid").top).toEqual(["UTC"]);
  });

  it("lists UTC once when the browser has it", () => {
    const list = zoneList(["UTC", "Europe/Madrid"], "UTC");
    expect(list.top).toEqual(["UTC"]);
    expect(list.groups.flatMap((g) => g.zones)).not.toContain("UTC");
  });

  it("keeps a saved value the browser does not list", () => {
    const list = zoneList(["Europe/Madrid"], "Asia/Calcutta");
    expect(list.top).toEqual(["UTC", "Asia/Calcutta"]);
  });

  it("does not repeat a saved value the browser lists", () => {
    const list = zoneList(["Europe/Madrid"], "Europe/Madrid");
    expect(list.top).toEqual(["UTC"]);
    expect(list.groups).toEqual([{ region: "Europe", zones: ["Europe/Madrid"] }]);
  });

  it("puts names without a region after UTC", () => {
    expect(zoneList(["GMT", "Europe/Madrid"], "UTC").top).toEqual(["UTC", "GMT"]);
  });

  it("ignores an empty saved value", () => {
    expect(zoneList([], "  ").top).toEqual(["UTC"]);
  });
});
