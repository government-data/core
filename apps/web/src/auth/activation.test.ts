import { describe, expect, it } from "vitest";
import { afterActivation } from "./activation";

describe("after an activation", () => {
  it("signs in and lands on the path the link names, of this site only", () => {
    const dash = "/bi-superset/superset/dashboard/qd-advisor-es/?native_filters=(x)";
    expect(afterActivation(`?next=${encodeURIComponent(dash)}`)).toBe(
      `/login?activated=1&next=${encodeURIComponent(dash)}`,
    );
    expect(afterActivation("")).toBe("/login?activated=1");
    expect(afterActivation("?next=//evil.example/x")).toBe("/login?activated=1");
    expect(afterActivation("?next=https://evil.example")).toBe("/login?activated=1");
  });
});
