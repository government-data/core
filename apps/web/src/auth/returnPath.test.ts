import { describe, expect, it } from "vitest";
import { afterActivation } from "./activation";
import { hasForbidden, localPath } from "./returnPath";

const ORIGIN = "https://qd.test";

/** What a browser does with `location.replace(value)` on this site. */
const resolvedOrigin = (value: string) => {
  try {
    return new URL(value, ORIGIN).origin;
  } catch {
    return "invalid";
  }
};

// Values a browser turns into another site: tab/CR/LF are dropped from URLs,
// a backslash is a slash in special schemes.
const TRICKS = [
  "/\t/evil.com",
  "/\n/evil.com",
  "/\r/evil.com",
  "/\t\\evil.com",
  "/\r\n/evil.com/x?y=1",
  "//evil.com",
  "/\\evil.com",
  "https://evil.com",
  "\t//evil.com",
];

/** A small seeded generator (no fast-check offline): xorshift32. */
function rng(seed: number) {
  let s = seed >>> 0 || 1;
  return () => {
    s ^= s << 13;
    s ^= s >>> 17;
    s ^= s << 5;
    return (s >>> 0) / 0x1_0000_0000;
  };
}

const PIECES = [
  "/",
  "/",
  "//",
  "\\",
  "\t",
  "\n",
  "\r",
  " ",
  "\u0000",
  "\u007f",
  ".",
  "..",
  "a",
  "evil.com",
  ":",
  "@",
  "?",
  "#",
  "%09",
  "%2F",
  "http:",
  "https://",
  "javascript:",
];

function arbitrary(next: () => number): string {
  const n = 1 + Math.floor(next() * 8);
  let s = next() < 0.8 ? "/" : "";
  for (let i = 0; i < n; i++) s += PIECES[Math.floor(next() * PIECES.length)];
  return s;
}

describe("return paths (defect 1)", () => {
  it("the tricks do leave the site in WHATWG URL semantics", () => {
    for (const v of TRICKS.slice(0, 5)) expect(resolvedOrigin(v)).not.toBe(ORIGIN);
  });

  it("refuses every trick", () => {
    for (const v of TRICKS) expect(localPath(v, ORIGIN)).toBeUndefined();
  });

  it("an activation link never passes one on", () => {
    for (const v of TRICKS) {
      expect(afterActivation(`?next=${encodeURIComponent(v)}`, ORIGIN)).toBe("/login?activated=1");
    }
  });

  it("keeps this site's paths as they are", () => {
    for (const v of [
      "/",
      "/home",
      "/bi/superset/dashboard/qd-advisor-es/?native_filters=(x)",
      "/api/oauth/authorize?redirect_uri=https://app.example/cb&state=x",
      "/docs/es/#a//b",
      "/a/../b",
    ]) {
      expect(localPath(v, ORIGIN)).toBe(v);
    }
  });

  it("property: whatever it accepts is a path that stays on this site", () => {
    const next = rng(20261220);
    for (let i = 0; i < 20_000; i++) {
      const v = arbitrary(next);
      const got = localPath(v, ORIGIN);
      if (got !== undefined) {
        expect(got).toBe(v);
        expect(v.startsWith("/")).toBe(true);
        expect(resolvedOrigin(v)).toBe(ORIGIN);
      } else if (v.startsWith("/") && !hasForbidden(v)) {
        // Refused without a forbidden character: only because it leaves.
        expect(resolvedOrigin(v)).not.toBe(ORIGIN);
      }
    }
  });
});
