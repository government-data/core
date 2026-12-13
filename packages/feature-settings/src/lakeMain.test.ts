import { afterEach, describe, expect, it, vi } from "vitest";
import { createApiClient } from "@knime-orchestador/api-client";
import { mainLine } from "./lakeMain";
import { machinesApiWith, type MainLakeState } from "./machinesApi";

const ENDPOINT = "https://lake-1:9000";

const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });

/** A client over a fetch that answers `answers` in turn and keeps each request. */
function client(...answers: Response[]) {
  const seen: Request[] = [];
  vi.stubGlobal("fetch", async (request: Request) => {
    seen.push(request);
    return answers.shift() ?? json({}, 500);
  });
  return { api: machinesApiWith(createApiClient({ baseUrl: "http://qd.test/api" })), seen };
}

/** A state as the API answers it: everything empty but what is given. */
const state = (given: Partial<MainLakeState>): MainLakeState => ({
  state: "no_address",
  endpoint: null,
  drives_online: null,
  drives_offline: null,
  code: null,
  detail: null,
  ...given,
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("the main lake", () => {
  it("is read from the API with a GET and no key", async () => {
    const answered = state({
      state: "answered",
      endpoint: ENDPOINT,
      drives_online: 4,
      drives_offline: 0,
    });
    const { api, seen } = client(json(answered));

    const read = await api.mainState();

    expect([seen[0].method, new URL(seen[0].url).pathname]).toEqual([
      "GET",
      "/api/lake/main/state",
    ]);
    expect(seen[0].headers.get("x-csrf-token")).toBeNull();
    const line = mainLine(read);
    expect(line.tone).toBe("ok");
    expect(line.text).toContain("4");
  });

  it("says one drive in the singular", () => {
    const one = mainLine(state({ state: "answered", drives_online: 1, drives_offline: 0 }));
    expect(one.text).toMatch(/\b1 (drive|disco) /);
    expect(one.text).not.toMatch(/\b1 (drives|discos)/);
    const two = mainLine(state({ state: "answered", drives_online: 2, drives_offline: 0 }));
    expect(two.text).toMatch(/\b2 (drives|discos)/);
  });

  it("says what is missing, refused or not reached", () => {
    expect(mainLine(state({})).tone).toBe("error");
    const refused = mainLine(state({ state: "keys_refused", code: "SignatureDoesNotMatch" }));
    expect([refused.tone, refused.text.includes("SignatureDoesNotMatch")]).toEqual(["error", true]);
    const away = mainLine(state({ state: "unreachable", endpoint: ENDPOINT, detail: "timed out" }));
    expect([away.tone, away.text.includes("timed out")]).toEqual(["error", true]);
  });
});
