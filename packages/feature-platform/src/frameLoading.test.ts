import { describe, expect, it } from "vitest";
import { isDone, loaderIcon, loaderMode, type LoaderState } from "./frameLoading";

const base: LoaderState = {
  phase: "load",
  bar: true,
  wide: true,
  looking: false,
  found: false,
  overdue: false,
};
const mode = (s: Partial<LoaderState>) => loaderMode({ ...base, ...s });

describe("the loading screen between apps", () => {
  it("covers the whole page while an app with a bar loads on a wide page", () => {
    expect(mode({})).toBe("page");
    expect(mode({ phase: "bar", looking: true })).toBe("page");
  });

  it("ends when the bar is found or no longer looked for", () => {
    expect(mode({ phase: "bar", looking: true, found: true })).toBeUndefined();
    expect(mode({ phase: "bar", looking: false })).toBeUndefined();
    expect(isDone({ ...base, phase: "bar", looking: false })).toBe(true);
    expect(isDone({ ...base, phase: "load" })).toBe(false);
  });

  it("covers only the frame's area without a bar or on a phone, until the load", () => {
    expect(mode({ bar: false })).toBe("frame");
    expect(mode({ wide: false })).toBe("frame");
    expect(mode({ bar: false, phase: "bar" })).toBeUndefined();
    expect(mode({ wide: false, phase: "bar", looking: true })).toBeUndefined();
  });

  it("gives the shell's top bar back when the page is covered too long", () => {
    expect(mode({ overdue: true })).toBe("frame");
    expect(mode({ overdue: true, phase: "bar", looking: true })).toBeUndefined();
  });

  it("shows nothing without a first load (the app's own route changes)", () => {
    expect(mode({ phase: undefined, looking: true })).toBeUndefined();
  });

  it("takes the icon the shell's menu takes", () => {
    expect(loaderIcon("https://x.example/i.svg")).toBe("https://x.example/i.svg");
    expect(loaderIcon("/modules/docs/icon.svg")).toBe("/modules/docs/icon.svg");
    for (const bad of [undefined, "", "//x/i.svg", "http://x/i.svg", '/a"b', "/a//b", "j:x"]) {
      expect(loaderIcon(bad)).toBeUndefined();
    }
  });
});
