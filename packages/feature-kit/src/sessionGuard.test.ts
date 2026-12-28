import { describe, expect, it, vi } from "vitest";
import {
  factsFrom,
  isReturn,
  RETRY_AFTER_FAILURE_MS,
  SessionGuard,
  sessionLapsed,
  type SessionStatusAnswer,
} from "./sessionGuard";

const MIN = 60_000;

describe("sessionLapsed", () => {
  const facts = { absoluteAt: 100 * MIN, idleMs: 10 * MIN };

  it("holds past the idle window since the last use", () => {
    expect(sessionLapsed(facts, 0, 10 * MIN - 1)).toBe(false);
    expect(sessionLapsed(facts, 0, 10 * MIN)).toBe(true);
    expect(sessionLapsed(facts, 5 * MIN, 14 * MIN)).toBe(false);
  });

  it("holds past the absolute end however recent the use", () => {
    expect(sessionLapsed(facts, 99 * MIN, 100 * MIN)).toBe(true);
    expect(sessionLapsed(facts, 99 * MIN, 99.5 * MIN)).toBe(false);
  });

  it("without a known last use, only the absolute end counts", () => {
    expect(sessionLapsed(facts, undefined, 50 * MIN)).toBe(false);
    expect(sessionLapsed(facts, undefined, 100 * MIN)).toBe(true);
  });
});

describe("factsFrom", () => {
  it("counts the ends from the seconds left, in this browser's clock", () => {
    const answer: SessionStatusAnswer = {
      active: true,
      idle_left_secs: 420,
      absolute_left_secs: 3600,
      idle_timeout_secs: 600,
    };
    const { facts, lastUsed } = factsFrom(answer, 1_000_000);
    expect(facts).toEqual({ absoluteAt: 1_000_000 + 3_600_000, idleMs: 600_000 });
    // Used 180 s before (600 − 420).
    expect(lastUsed).toBe(1_000_000 - 180_000);
  });

  it("never puts the last use in the future", () => {
    const answer = {
      active: true,
      idle_left_secs: 900,
      absolute_left_secs: 900,
      idle_timeout_secs: 600,
    };
    expect(factsFrom(answer, 5000).lastUsed).toBe(5000);
  });
});

describe("isReturn", () => {
  it("is a shown tab, a focus, a click or a key; not a hidden tab nor a move", () => {
    expect(isReturn("visibilitychange", "visible")).toBe(true);
    expect(isReturn("visibilitychange", "hidden")).toBe(false);
    expect(isReturn("focus", undefined)).toBe(true);
    expect(isReturn("pointerdown", undefined)).toBe(true);
    expect(isReturn("keydown", undefined)).toBe(true);
    expect(isReturn("pointermove", undefined)).toBe(false);
    expect(isReturn("scroll", undefined)).toBe(false);
  });
});

/** A guard over a fake clock, server and kept last use. */
function harness(answers: (SessionStatusAnswer | null | Error)[]) {
  let now = 0;
  let kept: number | undefined;
  const status = vi.fn(async () => {
    const next = answers.shift();
    if (next instanceof Error) throw next;
    return next ?? null;
  });
  const expired = vi.fn();
  const guard = new SessionGuard({
    status,
    expired,
    now: () => now,
    lastUsed: () => kept,
    noteUsed: (at) => {
      if (kept === undefined || at > kept) kept = at;
    },
  });
  return {
    guard,
    status,
    expired,
    at: (t: number) => {
      now = t;
    },
    use: (t: number) => {
      kept = t;
    },
  };
}

const alive = (idleLeft: number): SessionStatusAnswer => ({
  active: true,
  idle_left_secs: idleLeft,
  absolute_left_secs: 12 * 3600,
  idle_timeout_secs: 600,
});

describe("SessionGuard", () => {
  it("asks once at start and not again while the session cannot have lapsed", async () => {
    const h = harness([alive(600)]);
    await h.guard.start();
    expect(h.status).toHaveBeenCalledTimes(1);
    h.at(5 * MIN);
    expect(h.guard.onEvent("pointerdown")).toBeUndefined();
    expect(h.guard.onEvent("visibilitychange", "visible")).toBeUndefined();
    expect(h.status).toHaveBeenCalledTimes(1);
    expect(h.expired).not.toHaveBeenCalled();
  });

  it("past the idle window, a return asks once and goes to sign in on 401", async () => {
    const h = harness([alive(600), null]);
    await h.guard.start();
    h.at(11 * MIN);
    await h.guard.onEvent("focus");
    expect(h.status).toHaveBeenCalledTimes(2);
    expect(h.expired).toHaveBeenCalledTimes(1);
    // Gone: nothing more asked.
    expect(h.guard.onEvent("keydown")).toBeUndefined();
  });

  it("a hidden tab or a mouse move never asks", async () => {
    const h = harness([alive(600)]);
    await h.guard.start();
    h.at(11 * MIN);
    expect(h.guard.onEvent("visibilitychange", "hidden")).toBeUndefined();
    expect(h.guard.onEvent("pointermove")).toBeUndefined();
    expect(h.status).toHaveBeenCalledTimes(1);
  });

  it("another tab's use counts: no request", async () => {
    const h = harness([alive(600)]);
    await h.guard.start();
    h.use(9 * MIN);
    h.at(11 * MIN);
    expect(h.guard.onEvent("pointerdown")).toBeUndefined();
    expect(h.status).toHaveBeenCalledTimes(1);
  });

  it("alive by the server (a use it did not see): the facts are set right, no second request", async () => {
    const h = harness([alive(600), alive(300)]);
    await h.guard.start();
    h.at(11 * MIN);
    await h.guard.onEvent("pointerdown");
    expect(h.status).toHaveBeenCalledTimes(2);
    expect(h.expired).not.toHaveBeenCalled();
    // Used 5 min before 11 min: lapses at 16 min, not before.
    h.at(15 * MIN);
    expect(h.guard.onEvent("keydown")).toBeUndefined();
    h.at(16 * MIN);
    expect(h.guard.onEvent("keydown")).toBeDefined();
  });

  it("one request at a time", async () => {
    const h = harness([alive(600), alive(600)]);
    await h.guard.start();
    h.at(11 * MIN);
    const first = h.guard.onEvent("focus");
    expect(h.guard.onEvent("pointerdown")).toBeUndefined();
    await first;
    expect(h.status).toHaveBeenCalledTimes(2);
  });

  it("a failed request (not a 401) neither signs out nor asks again at once", async () => {
    const h = harness([alive(600), new Error("502"), alive(600)]);
    await h.guard.start();
    h.at(11 * MIN);
    await h.guard.onEvent("focus");
    expect(h.expired).not.toHaveBeenCalled();
    h.at(11 * MIN + RETRY_AFTER_FAILURE_MS - 1);
    expect(h.guard.onEvent("focus")).toBeUndefined();
    h.at(11 * MIN + RETRY_AFTER_FAILURE_MS);
    await h.guard.onEvent("focus");
    expect(h.status).toHaveBeenCalledTimes(3);
  });

  it("with no facts (the start failed), a return asks", async () => {
    const h = harness([new Error("down"), null]);
    await h.guard.start();
    h.at(RETRY_AFTER_FAILURE_MS);
    await h.guard.onEvent("pointerdown");
    expect(h.expired).toHaveBeenCalledTimes(1);
  });

  it("past the absolute end, a return asks even right after a use", async () => {
    const h = harness([
      { active: true, idle_left_secs: 600, absolute_left_secs: 120, idle_timeout_secs: 600 },
      null,
    ]);
    await h.guard.start();
    h.use(2 * MIN);
    h.at(2 * MIN);
    await h.guard.onEvent("keydown");
    expect(h.expired).toHaveBeenCalledTimes(1);
  });
});
