import { describe, expect, it } from "vitest";
import { createApiClient, noteSessionUsed, SESSION_USED_KEY, usedTheSession } from "./index";

describe("createApiClient", () => {
  it("exposes the typed HTTP verb methods", () => {
    const client = createApiClient();
    // openapi-fetch clients carry a method per verb, each typed by the schema.
    expect(typeof client.GET).toBe("function");
    expect(typeof client.POST).toBe("function");
  });

  it("accepts an override base URL", () => {
    // A smoke check that construction with options does not throw; the URL
    // itself is exercised by real requests in the features that consume it.
    expect(() => createApiClient({ baseUrl: "https://api.example.com" })).not.toThrow();
  });
});

describe("the session's last use", () => {
  it("counts answers under 400 but the session's own status", () => {
    expect(usedTheSession("https://qd.test/api/auth/me", 200)).toBe(true);
    expect(usedTheSession("https://qd.test/api/settings/platform", 204)).toBe(true);
    expect(usedTheSession("https://qd.test/api/auth/session", 200)).toBe(false);
    expect(usedTheSession("https://qd.test/api/auth/session?x=1", 200)).toBe(false);
    expect(usedTheSession("https://qd.test/api/auth/me", 401)).toBe(false);
    expect(usedTheSession("https://qd.test/api/users", 500)).toBe(false);
  });

  it("is kept for every tab and never moved back", () => {
    const kept = new Map<string, string>();
    const storage = {
      getItem: (k: string) => kept.get(k) ?? null,
      setItem: (k: string, v: string) => void kept.set(k, v),
    };
    const before = globalThis.localStorage;
    Object.defineProperty(globalThis, "localStorage", { value: storage, configurable: true });
    try {
      noteSessionUsed(2000);
      expect(kept.get(SESSION_USED_KEY)).toBe("2000");
      noteSessionUsed(1000);
      expect(kept.get(SESSION_USED_KEY)).toBe("2000");
      noteSessionUsed(3000);
      expect(kept.get(SESSION_USED_KEY)).toBe("3000");
    } finally {
      Object.defineProperty(globalThis, "localStorage", { value: before, configurable: true });
    }
  });
});
