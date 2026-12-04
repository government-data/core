import { afterEach, describe, expect, it, vi } from "vitest";
import { createApiClient } from "@knime-orchestador/api-client";
import { canAddMachine, joinOutcome, requestJoin } from "./joinRequest";
import { machinesApiWith, type JoinToken } from "./machinesApi";

// Synthetic values: no real token, address or hash.
const TOKEN = "qdj_synthetic-test-token";
const COMMAND = `curl -fsSk --proto '=https' -o qd-join.sh 'https://qd.test/api/install/join.sh' \\
&& echo 'aaaa  qd-join.sh' | sha256sum -c - \\
&& sh qd-join.sh --url 'https://qd.test' --role worker \\
     --ca-sha256 'bbbb' --token '${TOKEN}'`;

const answer = (over: Partial<JoinToken> = {}): JoinToken => ({
  token: TOKEN,
  role: "worker",
  expires_at: 1_700_003_600,
  install: {
    script_url: "https://qd.test/api/install/join.sh",
    script_sha256: "aaaa",
    ca_sha256: "bbbb",
    command: COMMAND,
  },
  ...over,
});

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

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("offering to add a machine", () => {
  it("is offered to whoever may manage machines while there is a CA", () => {
    expect(canAddMachine(true, true)).toBe(true);
  });

  it("is not offered without admin:ManageMachines, nor without a CA", () => {
    expect(canAddMachine(false, true)).toBe(false);
    expect(canAddMachine(false, false)).toBe(false);
    expect(canAddMachine(true, false)).toBe(false);
  });
});

describe("the roles a machine may join with", () => {
  it("are those the installed modules declare, from the API", async () => {
    const { api, seen } = client(json({ roles: ["lake", "trino-worker"] }));
    expect(await api.joinRoles()).toEqual(["lake", "trino-worker"]);
    expect(new URL(seen[0].url).pathname).toBe("/api/machines/join-roles");
  });
});

describe("asking for a join token", () => {
  it("posts the role alone with the CSRF header", async () => {
    vi.stubGlobal("document", { cookie: "lang=es; csrf=c%2Bsrf" });
    const { api, seen } = client(json(answer(), 201));

    await requestJoin(api, "worker");

    expect(seen).toHaveLength(1);
    const [request] = seen;
    expect([request.method, new URL(request.url).pathname]).toEqual([
      "POST",
      "/api/machines/join-tokens",
    ]);
    expect(request.headers.get("x-csrf-token")).toBe("c+srf");
    expect(await request.json()).toEqual({ role: "worker" });
  });

  it("gives the command to show when the API built one, and not the bare token", async () => {
    const { api } = client(json(answer(), 201));

    const outcome = await requestJoin(api, "worker");

    expect(outcome).toEqual({
      kind: "command",
      command: COMMAND,
      role: "worker",
      expiresAt: 1_700_003_600,
    });
  });

  it("gives the token alone when there is no command", () => {
    expect(joinOutcome(answer({ role: "worker", install: null }))).toEqual({
      kind: "token",
      token: TOKEN,
      role: "worker",
      expiresAt: 1_700_003_600,
    });
    expect(joinOutcome(answer({ install: undefined })).kind).toBe("token");
  });
});

describe("a join token refused", () => {
  it("is refused to a person without the action as the API refuses it", async () => {
    const { api } = client(json({}, 403));
    await expect(requestJoin(api, "worker")).rejects.toMatchObject({ status: 403 });
  });

  it("gives the API's message without a CA", async () => {
    const { api } = client(json({ code: "no_ca", message: "No CA yet" }, 503));
    await expect(requestJoin(api, "worker")).rejects.toMatchObject({
      status: 503,
      code: "no_ca",
      message: "No CA yet",
    });
  });
});
