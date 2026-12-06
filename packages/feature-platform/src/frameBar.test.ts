import { describe, expect, it } from "vitest";
import {
  AVATAR_INSET_PX,
  DARK_INK,
  LIGHT_INK,
  avatarPoint,
  backgroundOf,
  barCss,
  barShownAt,
  barGeometry,
  inkFor,
  isSelector,
  stuckCss,
  type Rgba,
} from "./frameBar";

describe("selectors", () => {
  it("take the ones the modules declare", () => {
    for (const good of [
      "header",
      'header button:has(img[alt="User avatar"])',
      "#main-menu",
      '#main-menu li:has([data-menu-id$="theme-sub-menu"])',
      "#main-menu li:has(.f16)",
      "header:not(.page-header)",
      "header:not(.page-header) > :last-child",
      "header.header",
      "header.topbar",
      'nav ~ div + p * a[href^="x"][href$="y"][lang|="en"]',
      "li:nth-child(2n+1):first-child:last-of-type:first-of-type",
      "a:is(.x):where(.y):nth-of-type(odd)",
      '[title="a ] ( b"]',
      'a:not([b="c"])',
      "a".repeat(200),
    ]) {
      expect(isSelector(good), good).toBe(true);
    }
  });

  it("refuse anything else", () => {
    for (const bad of [
      "",
      "   ",
      "a".repeat(201),
      "a{",
      "a}",
      "a;",
      "@import",
      "a\\b",
      "a/b",
      "a<b",
      "a!",
      "a,b",
      "a[x='y']",
      "a%",
      "a\tb",
      "a\nb",
      "a\u007f",
      "á",
      "a&b",
      "a:has(url(x))",
      '[x="URL(y)"]',
      "a[x",
      "a]",
      "a:not(b",
      "a:not(b))",
      "a:not([b)]",
      'a[x="y]',
      'a "b"',
      'a:not("b")',
      "a:hover",
      "a:first-childish",
      "a:nth-last-child(2)",
      "a:NOT(b)",
      "a:not",
      "a:",
      'a[x="b:c"]',
      "a::before",
      42,
    ]) {
      expect(isSelector(bad), String(bad)).toBe(false);
    }
  });
});

describe("the CSS", () => {
  it("is built from the parts alone", () => {
    expect(barCss({ selector: "#main-menu", hide: ["#main-menu li:has(.f16)"], room: 10 })).toBe(
      "#main-menu { padding-inline-end: 10rem !important; }\n" +
        "#main-menu li:has(.f16) { display: none !important; }",
    );
    expect(barCss({ selector: "header" })).toBe("");
  });

  it("leaves out what fails the check or the page's parser", () => {
    expect(barCss({ selector: "a{}" })).toBeUndefined();
    expect(barCss({ selector: "header", room: 10 }, () => false)).toBeUndefined();
    const css = barCss(
      { selector: "header", hide: ["a,b", "x { color: red }", ".ok", ".refused"] },
      (s) => s !== ".refused",
    );
    expect(css).toBe(".ok { display: none !important; }");
    for (const room of [0, 17, 2.5, Number.NaN]) {
      expect(barCss({ selector: "header", room })).toBe("");
    }
    const nine = Array.from({ length: 9 }, (_, i) => `.h${i}`);
    expect(barCss({ selector: "header", hide: nine })?.split("\n")).toHaveLength(8);
  });
});

describe("the ink", () => {
  it("is light over a dark bar and dark over a light one", () => {
    expect(inkFor([24, 27, 31, 1])).toBe(LIGHT_INK);
    expect(inkFor([20, 20, 20, 1])).toBe(LIGHT_INK);
    expect(inkFor([255, 255, 255, 1])).toBe(DARK_INK);
    expect(inkFor([246, 247, 249, 1])).toBe(DARK_INK);
    // Green weighs most: luminance 0.7152 × 180 ≈ 129.
    expect(inkFor([0, 180, 0, 1])).toBe(DARK_INK);
    expect(inkFor([0, 170, 0, 1])).toBe(LIGHT_INK);
    expect(inkFor(undefined)).toBe(DARK_INK);
  });

  it("reads the first background that is not transparent, from the bar up", () => {
    interface El {
      bg: string;
      parentElement: El | null;
    }
    const html: El = { bg: "rgb(11, 14, 20)", parentElement: null };
    const body: El = { bg: "rgba(0, 0, 0, 0)", parentElement: html };
    const bar: El = { bg: "transparent", parentElement: body };
    const parse = (c: string): Rgba | undefined => {
      const m = /^rgba?\((\d+), (\d+), (\d+)(?:, ([\d.]+))?\)$/.exec(c);
      return m ? [+m[1], +m[2], +m[3], m[4] === undefined ? 1 : +m[4]] : undefined;
    };
    expect(backgroundOf(bar, (e) => e.bg, parse)).toEqual([11, 14, 20, 1]);
    html.bg = "rgba(0, 0, 0, 0)";
    expect(backgroundOf(bar, (e) => e.bg, parse)).toBeUndefined();
  });
});

describe("the geometry", () => {
  it("puts the avatar as high as the bar at its right end", () => {
    expect(barGeometry({ top: 0, height: 48, right: 1440 }, 1440, 1440)).toEqual({
      top: 0,
      height: 48,
      right: 0,
    });
    expect(barGeometry({ top: 8, height: 61, right: 1400 }, 1440, 1440)).toEqual({
      top: 8,
      height: 61,
      right: 40,
    });
  });

  it("keeps the top bar for a bar with no height or a phone's width", () => {
    expect(barGeometry({ top: 0, height: 0, right: 1440 }, 1440, 1440)).toBeUndefined();
    expect(barGeometry({ top: 0, height: 48, right: 768 }, 768, 768)).toBeUndefined();
    expect(barGeometry({ top: 0, height: 48, right: 769 }, 769, 769)).toBeDefined();
  });
});

describe("the avatar's spot", () => {
  it("is the avatar's center: inset from the bar's right end, half its height down", () => {
    expect(avatarPoint({ top: 0, height: 48, right: 0 }, 1440)).toEqual({
      x: 1440 - AVATAR_INSET_PX,
      y: 24,
    });
    expect(avatarPoint({ top: 10, height: 56, right: 100 }, 1440)).toEqual({
      x: 1340 - AVATAR_INSET_PX,
      y: 38,
    });
    expect(avatarPoint({ top: 0, height: 48, right: 1430 }, 1440).x).toBe(0);
  });

  /** A stand-in element tree: each node knows its parent. */
  interface Node {
    parent?: Node;
  }
  const tree = (bar: Node) => ({
    contains: (other: Node) => {
      for (let at: Node | undefined = other; at; at = at.parent) if (at === bar) return true;
      return false;
    },
  });

  it("shows the bar when the hit is the bar, its room or a control inside it", () => {
    const bar: Node = {};
    const button: Node = { parent: bar };
    const icon: Node = { parent: button };
    // The room the avatar keeps is the bar's own padding: the hit is the bar.
    expect(barShownAt(tree(bar), bar)).toBe(true);
    expect(barShownAt(tree(bar), icon)).toBe(true);
    expect(barShownAt(tree(bar), null)).toBe(true);
  });

  it("is covered by anything else of the app over that spot", () => {
    const body: Node = {};
    const bar: Node = { parent: body };
    const drawer: Node = { parent: body };
    const close: Node = { parent: drawer };
    expect(barShownAt(tree(bar), close)).toBe(false);
    expect(barShownAt(tree(bar), drawer)).toBe(false);
    expect(barShownAt(tree(bar), body)).toBe(false);
  });
});

describe("the bar kept at the top while merged", () => {
  it("is sticky at the top, above the page's flow when it sets no z-index", () => {
    expect(stuckCss("#main-menu", "static", "auto")).toBe(
      "#main-menu { position: sticky !important; top: 0 !important; z-index: 1 !important; }",
    );
    expect(stuckCss("header", "relative", "3")).toBe(
      "header { position: sticky !important; top: 0 !important; }",
    );
  });

  it("is left alone when it already stays", () => {
    expect(stuckCss("header.header", "fixed", "auto")).toBe("");
    expect(stuckCss("header.topbar", "sticky", "20")).toBe("");
  });
});
