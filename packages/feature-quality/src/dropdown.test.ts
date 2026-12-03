import { describe, expect, it } from "vitest";
import { placement } from "./dropdown";

const button = { top: 500, bottom: 540, left: 30, width: 200 };

describe("a dropdown's list", () => {
  it("goes under its button when there is room", () => {
    expect(placement(button, 1000)).toEqual({ left: 30, width: 200, top: 542, maxHeight: 320 });
  });
  it("goes over it when there is more room above", () => {
    expect(placement(button, 600)).toEqual({ left: 30, width: 200, bottom: 102, maxHeight: 320 });
  });
  it("is as tall as the room it has", () => {
    expect(placement({ ...button, top: 100, bottom: 140 }, 300).maxHeight).toBe(152);
  });
});
