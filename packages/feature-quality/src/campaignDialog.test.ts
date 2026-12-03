import { describe, expect, it } from "vitest";
import { dialogOf } from "./campaigns";

describe("the campaign dialog the path opens", () => {
  it("none on the list", () => {
    expect(dialogOf(undefined)).toBeUndefined();
    expect(dialogOf("")).toBeUndefined();
  });
  it("a new draft", () => expect(dialogOf("new")).toEqual({}));
  it("a campaign, on its summary or, to edit it, on its scope", () => {
    expect(dialogOf("c1")).toEqual({ id: "c1", tab: "summary" });
    expect(dialogOf("c1/edit")).toEqual({ id: "c1", tab: "scope" });
    expect(dialogOf("c1/")).toEqual({ id: "c1", tab: "summary" });
  });
});
