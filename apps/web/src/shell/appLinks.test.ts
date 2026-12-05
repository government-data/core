import { describe, expect, it } from "vitest";
import { appHref, openApp } from "./appLinks";

describe("appHref", () => {
  it("opens a module's page inside, by its id", () => {
    expect(
      appHref({ kind: "module", id: "docs", name: "Guide", detail: "", url: "/docs/es/" }),
    ).toBe("/apps/docs");
  });

  it("opens an application inside, by its id", () => {
    const app = {
      kind: "app" as const,
      id: "lake",
      name: "Lake",
      detail: "",
      url: "https://lake.test/",
    };
    expect(appHref(app)).toBe("/apps/lake");
  });

  it("keeps the address of an entry without an id", () => {
    expect(appHref({ kind: "module", name: "Guide", detail: "", url: "/docs/" })).toBe("/docs/");
  });
});

describe("openApp", () => {
  it("is the id under /apps/, with or without a page of it", () => {
    expect(openApp("/apps/observability")).toBe("observability");
    expect(openApp("/apps/docs/es/guide/")).toBe("docs");
  });

  it("is none on Government Data's own pages", () => {
    expect(openApp("/settings")).toBeUndefined();
    expect(openApp("/apps")).toBeUndefined();
  });
});
