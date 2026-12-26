import { afterEach, describe, expect, it, vi } from "vitest";
import { endedOnError, frameLoaded, retryDelay, retryFrame, RETRY_DELAYS } from "./frameRetry";

describe("a frame that ended on the browser's error page", () => {
  afterEach(() => vi.useRealTimers());

  it("is a page of this site's app, not another origin's", () => {
    expect(endedOnError("/bi/superset/welcome/", "https://qd.test")).toBe(true);
    expect(endedOnError("https://qd.test/grafana/", "https://qd.test")).toBe(true);
    expect(endedOnError("https://idp.example/app", "https://qd.test")).toBe(false);
    expect(endedOnError("not a url", "https://qd.test")).toBe(false);
  });

  it("is loaded again a few times, waiting longer each time", () => {
    expect(RETRY_DELAYS.map((_, i) => retryDelay(i))).toEqual([...RETRY_DELAYS]);
    expect(retryDelay(RETRY_DELAYS.length)).toBeUndefined();
  });

  it("loads its address again until the tries are spent, from zero after a load", () => {
    vi.useFakeTimers();
    const loads: string[] = [];
    const frame = {
      isConnected: true,
      getAttribute: (name: string) => (name === "src" ? "/bi/superset/welcome/" : null),
      set src(v: string) {
        loads.push(v);
      },
    } as unknown as HTMLIFrameElement;
    for (let i = 0; i < RETRY_DELAYS.length; i++) expect(retryFrame(frame)).toBe(true);
    expect(retryFrame(frame)).toBe(false);
    vi.runAllTimers();
    expect(loads).toEqual(RETRY_DELAYS.map(() => "/bi/superset/welcome/"));
    frameLoaded(frame);
    expect(retryFrame(frame)).toBe(true);
  });
});
