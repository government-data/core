import { afterEach, describe, expect, it, vi } from "vitest";
import { expiryOfDay, serviceAccountState } from "./serviceAccounts";
import { iamApi } from "./iamApi";

const NOW = new Date("2026-12-20T12:00:00Z");

describe("serviceAccountState", () => {
  it("is active with neither a disabling nor a past expiry", () => {
    expect(serviceAccountState({ disabled_at: null, expires_at: null }, NOW)).toBe("active");
    expect(
      serviceAccountState({ disabled_at: null, expires_at: "2027-01-01T00:00:00Z" }, NOW),
    ).toBe("active");
  });

  it("says disabled before expired", () => {
    expect(
      serviceAccountState(
        { disabled_at: "2026-12-01T00:00:00Z", expires_at: "2026-12-02T00:00:00Z" },
        NOW,
      ),
    ).toBe("disabled");
  });

  it("is expired from its expiry on", () => {
    expect(serviceAccountState({ disabled_at: null, expires_at: NOW.toISOString() }, NOW)).toBe(
      "expired",
    );
  });
});

describe("expiryOfDay", () => {
  it("is the day's last second in the local zone", () => {
    const at = new Date(expiryOfDay("2027-03-10")!);
    expect([at.getFullYear(), at.getMonth(), at.getDate(), at.getHours(), at.getMinutes()]).toEqual(
      [2027, 2, 10, 23, 59],
    );
  });

  it("is nothing without a real day", () => {
    expect(expiryOfDay("")).toBeNull();
    expect(expiryOfDay("2027-02-30")).toBeNull();
    expect(expiryOfDay("10/03/2027")).toBeNull();
  });
});

describe("iamApi service accounts", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("rotates, disables and enables at their routes", async () => {
    const seen: { method: string; url: string; csrf: string }[] = [];
    vi.stubGlobal("document", { cookie: "csrf=c5rf" });
    vi.stubGlobal("fetch", async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
      const method = init?.method ?? (input instanceof Request ? input.method : "GET");
      const csrf = new Headers(init?.headers).get("x-csrf-token") ?? "";
      seen.push({ method, url, csrf });
      const body = url.endsWith("/rotate")
        ? { id: "a b", name: "etl", access_key: "CALX", token: "CALX.s" }
        : null;
      return body
        ? new Response(JSON.stringify(body), {
            status: 200,
            headers: { "content-type": "application/json" },
          })
        : new Response(null, { status: 204 });
    });
    const rotated = await iamApi.rotateServiceAccount("a b");
    expect(rotated.token).toBe("CALX.s");
    await iamApi.setServiceAccountDisabled("a b", true);
    await iamApi.setServiceAccountDisabled("a b", false);
    expect(seen.map((s) => `${s.method} ${s.url.replace(/^.*\/iam/, "/iam")}`)).toEqual([
      "POST /iam/service-accounts/a%20b/rotate",
      "POST /iam/service-accounts/a%20b/disable",
      "POST /iam/service-accounts/a%20b/enable",
    ]);
    expect(seen.every((s) => s.csrf === "c5rf")).toBe(true);
  });
});
