import { describe, expect, it } from "vitest";
import { frameBase, frameSrc, isSignInPage, shellPath, withoutParams } from "./appFramePath";

describe("frameBase", () => {
  it("is the first segment of a module's path", () => {
    expect(frameBase("/bi/")).toBe("/bi/");
    expect(frameBase("/docs/es/")).toBe("/docs/");
    expect(frameBase("/lake/console/")).toBe("/lake/");
  });

  it("is the root of an application's address", () => {
    expect(frameBase("https://lake.example.test/")).toBe("/");
    expect(frameBase("https://lake.example.test/console/")).toBe("/console/");
  });
});

describe("frameSrc", () => {
  it("opens the entry without a rest", () => {
    expect(frameSrc("/docs/es/", "")).toBe("/docs/es/");
    expect(frameSrc("/grafana/", "/")).toBe("/grafana/");
  });

  it("opens a deep link under the module's base", () => {
    expect(frameSrc("/grafana/", "d/abc", "?from=now-1h", "#p")).toBe(
      "/grafana/d/abc?from=now-1h#p",
    );
    expect(frameSrc("/docs/es/", "en/guide/")).toBe("/docs/en/guide/");
    expect(frameSrc("https://lake.example.test/", "browser")).toBe(
      "https://lake.example.test/browser",
    );
  });

  it("never leaves the base", () => {
    expect(frameSrc("/bi/", "../api/x")).toBe("/bi/");
    expect(frameSrc("/bi/", "a/../../x")).toBe("/bi/");
    expect(frameSrc("/bi/", "a//evil.test")).toBe("/bi/");
    expect(frameSrc("/bi/", "a\\b")).toBe("/bi/");
  });
});

describe("shellPath", () => {
  it("writes the frame's page under /apps/<id>", () => {
    expect(shellPath("observability", "/grafana/", "/grafana/d/abc", "?x=1", "#h")).toBe(
      "/apps/observability/d/abc?x=1#h",
    );
    expect(shellPath("docs", "/docs/es/", "/docs/es/")).toBe("/apps/docs/es/");
    expect(shellPath("bi", "/bi/", "/bi")).toBe("/apps/bi");
  });

  it("round-trips with frameSrc", () => {
    const shell = shellPath("docs", "/docs/es/", "/docs/en/a/", "?q=1");
    expect(shell).toBe("/apps/docs/en/a/?q=1");
    expect(frameSrc("/docs/es/", "en/a/", "?q=1")).toBe("/docs/en/a/?q=1");
  });

  it("leaves Government Data's address alone outside the base", () => {
    expect(shellPath("bi", "/bi/", "/api/auth/oidc/authorize")).toBeUndefined();
    expect(shellPath("bi", "/bi/", "/bin/x")).toBeUndefined();
  });
});

describe("withoutParams", () => {
  it("drops the named parameters only", () => {
    expect(withoutParams("?orgId=1&from=now-6h&timezone=UTC&to=now", ["timezone"])).toBe(
      "?orgId=1&from=now-6h&to=now",
    );
    expect(withoutParams("?timezone=UTC", ["timezone"])).toBe("");
  });

  it("leaves a search without them as it was", () => {
    expect(withoutParams("?a=%20b&c", ["timezone"])).toBe("?a=%20b&c");
    expect(withoutParams("?timezone=UTC", [])).toBe("?timezone=UTC");
    expect(withoutParams("", ["timezone"])).toBe("");
  });
});

describe("isSignInPage", () => {
  it("is Government Data's sign-in only", () => {
    expect(isSignInPage("/login")).toBe(true);
    expect(isSignInPage("/login/")).toBe(true);
    expect(isSignInPage("/bi/login/")).toBe(false);
    expect(isSignInPage("/orchestrator/login")).toBe(false);
    expect(isSignInPage("/loginx")).toBe(false);
  });
});
