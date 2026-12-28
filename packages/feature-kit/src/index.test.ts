import { describe, expect, it, vi } from "vitest";
import {
  DEFAULT_NAV_ORDER,
  defineFeature,
  isRoleAllowed,
  landingOf,
  landsElsewhere,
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

describe("landingOf", () => {
  it("is the page /access/me names, none when it names none or is not known yet", () => {
    const url = "/bi/superset/dashboard/qd-owners-es/";
    expect(landingOf({ landing: { module: "bi-superset", url } })?.url).toBe(url);
    expect(landsElsewhere({ landing: { module: "bi-superset", url } })).toBe(true);
    expect(landingOf({ landing: null })).toBeUndefined();
    expect(landsElsewhere({})).toBe(false);
    expect(landsElsewhere(undefined)).toBe(false);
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
