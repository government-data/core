import { describe, expect, it, vi } from "vitest";
import {
  DEFAULT_NAV_ORDER,
  defineFeature,
  isRoleAllowed,
  onlyAdvisor,
  onSignOut,
  sessionExpired,
  sessionInitial,
  signedOut,
  type FeatureModule,
} from "./index";

describe("defineFeature", () => {
  it("returns the module unchanged (identity)", () => {
    const feature: FeatureModule = {
      id: "sample",
      title: "Sample",
      routes: [{ path: "/sample", component: () => null }],
    };
    expect(defineFeature(feature)).toBe(feature);
  });
});

describe("DEFAULT_NAV_ORDER", () => {
  it("is a stable numeric fallback weight", () => {
    expect(DEFAULT_NAV_ORDER).toBe(100);
  });
});

describe("isRoleAllowed", () => {
  it("returns true when allowedRoles is undefined", () => {
    expect(isRoleAllowed("viewer")).toBe(true);
  });

  it("returns true when allowedRoles is empty", () => {
    expect(isRoleAllowed("viewer", [])).toBe(true);
  });

  it("returns true when userRole is in allowedRoles", () => {
    expect(isRoleAllowed("admin", ["admin", "owner"])).toBe(true);
  });

  it("returns false when userRole is not in allowedRoles", () => {
    expect(isRoleAllowed("viewer", ["admin"])).toBe(false);
  });
});

describe("the session ending", () => {
  it("has every feature forget what it kept, signing out or expired", () => {
    const forget = vi.fn();
    onSignOut(forget);
    signedOut();
    expect(forget).toHaveBeenCalledTimes(1);
    vi.stubGlobal("window", { location: { pathname: "/login", search: "" } });
    sessionExpired();
    vi.unstubAllGlobals();
    expect(forget).toHaveBeenCalledTimes(2);
  });
});

describe("onlyAdvisor", () => {
  const me = (actions: string[], is_admin = false) => ({ is_admin, actions });
  it("is someone whose every action reads the advisors' dashboard", () => {
    expect(onlyAdvisor(me(["quality:ViewOwnAdvisor"]))).toBe(true);
    expect(onlyAdvisor(me(["quality:ViewAllAdvisors", "quality:ViewOfficeAdvisors"]))).toBe(true);
  });
  it("is not a steward, an admin, someone with no action or not known yet", () => {
    expect(onlyAdvisor(me(["quality:ViewAllAdvisors", "quality:ViewRules"]))).toBe(false);
    expect(onlyAdvisor(me(["quality:ViewOwnAdvisor"], true))).toBe(false);
    expect(onlyAdvisor(me([]))).toBe(false);
    expect(onlyAdvisor(undefined)).toBe(false);
  });
});

describe("sessionInitial", () => {
  it("takes the name's first letter, else the email's", () => {
    expect(sessionInitial({ display_name: "carla ruiz", email: "u@x.co" })).toBe("C");
    expect(sessionInitial({ display_name: "  ", email: "ana@x.co" })).toBe("A");
    expect(sessionInitial({ display_name: null, email: undefined })).toBe("?");
    expect(sessionInitial({ display_name: "Ñandú" })).toBe("Ñ");
  });
});
