import { describe, expect, it } from "vitest";
import { appIcon, isModulePage } from "./api";

describe("a module's menu entry", () => {
  const entry = (url: string, kind: "module" | "app" = "module") => ({
    kind,
    name: "User guide",
    detail: "",
    url,
  });

  it("is a path of this site", () => {
    expect(isModulePage(entry("/docs/"))).toBe(true);
    expect(isModulePage(entry("/docs/es/"))).toBe(true);
  });

  it("never another site, nor an entry that is not a module", () => {
    expect(isModulePage(entry("//evil.test/"))).toBe(false);
    expect(isModulePage(entry("https://evil.test/"))).toBe(false);
    expect(isModulePage(entry("/\\evil.test"))).toBe(false);
    expect(isModulePage(entry("/docs/", "app"))).toBe(false);
  });
});

describe("an entry's icon", () => {
  const entry = (icon: string | null) => ({
    kind: "module" as const,
    name: "Lake",
    detail: "",
    url: "/lake/",
    icon,
  });

  it("is a path of this site or https", () => {
    expect(appIcon(entry("/api/settings/account/apps/lake/icon"))).toBe(
      "/api/settings/account/apps/lake/icon",
    );
    expect(appIcon(entry("https://rustfs.example.test/icon.svg"))).toBe(
      "https://rustfs.example.test/icon.svg",
    );
    expect(appIcon(entry(null))).toBeUndefined();
  });

  it("never another site, a scheme or what could leave the CSS url", () => {
    for (const bad of [
      "//evil.test/icon.svg",
      "/\\evil.test/icon.svg",
      "http://evil.test/icon.svg",
      "javascript:alert(1)",
      "data:image/svg+xml,<svg/>",
      '/icon.svg") , url("https://evil.test',
      "/a//b",
      "icon.svg",
    ]) {
      expect(appIcon(entry(bad))).toBeUndefined();
    }
  });
});
