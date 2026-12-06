import { afterEach, describe, expect, it, vi } from "vitest";
import {
  FrameFollower,
  LOCK_WAIT_MS,
  fill,
  isModuleKey,
  lockName,
  requestUrl,
  type LockRequester,
  type MenuFrame,
} from "./frameFollow";

/** A page stand-in: what was written, asked and reloaded. */
function host(answers: boolean[] = []) {
  const calls: { url: string; init: RequestInit }[] = [];
  const stored: Record<string, string> = {};
  let reloads = 0;
  return {
    calls,
    stored,
    reloads: () => reloads,
    host: {
      fetch: (url: string, init: RequestInit) => {
        calls.push({ url, init });
        return Promise.resolve({ ok: answers.length ? (answers.shift() ?? true) : true });
      },
      setItem: (k: string, v: string) => {
        stored[k] = v;
      },
      reload: () => {
        reloads += 1;
      },
    },
  };
}

describe("templates", () => {
  it("fill the block's own placeholder", () => {
    expect(fill("{theme}", "theme", "dark")).toBe("dark");
    expect(fill("x-{lang}-{lang}", "lang", "es")).toBe("x-es-es");
    expect(fill("{lang}", "theme", "dark")).toBe("{lang}");
  });

  it("write no key of the core's", () => {
    expect(isModuleKey("active_theme")).toBe(true);
    for (const bad of ["starlight-theme", "orq.lang", "qd.x", "a b", ""]) {
      expect(isModuleKey(bad)).toBe(false);
    }
  });
});

describe("requestUrl", () => {
  it("stays under the entry's route base", () => {
    expect(requestUrl("/bi/superset/welcome/", "lang/{lang}", "lang", "es")).toBe("/bi/lang/es");
    expect(requestUrl("/grafana/", "api/user/preferences", "theme", "dark")).toBe(
      "/grafana/api/user/preferences",
    );
  });

  it("encodes the value and refuses a path that would leave the base", () => {
    expect(requestUrl("/bi/", "lang/{lang}", "lang", "../x")).toBe("/bi/lang/..%2Fx");
    for (const bad of [
      "/api",
      "../api",
      "a/../b",
      "a//b",
      "a\\b",
      "https://x.test/",
      "a?..",
      "{user}",
    ]) {
      expect(requestUrl("/bi/", bad, "lang", "es"), bad).toBeUndefined();
    }
    expect(requestUrl("https://x.test/", "api", "lang", "es")).toBeUndefined();
    expect(requestUrl("//x.test/", "api", "lang", "es")).toBeUndefined();
  });
});

const PREFERENCES: MenuFrame = {
  theme: {
    request: { method: "PATCH", path: "api/prefs", body: { theme: "{theme}" } },
    reload: true,
  },
  lang: {
    values: { es: "es-ES", en: "en-US" },
    storage: { lang: "{lang}", "starlight-theme": "{lang}" },
    reload: true,
  },
};

describe("FrameFollower", () => {
  it("writes storage and asks before the first load, without reloading", async () => {
    const page = host();
    const f = new FrameFollower(PREFERENCES, "/mod/", page.host);
    await f.open({ theme: "dark", lang: "es" });
    expect(page.stored).toEqual({ lang: "es-ES" });
    expect(page.calls).toHaveLength(1);
    const { url, init } = page.calls[0];
    expect(url).toBe("/mod/api/prefs");
    expect(init).toMatchObject({ method: "PATCH", credentials: "same-origin", redirect: "manual" });
    expect(JSON.parse(String(init.body))).toEqual({ theme: "dark" });
    expect(page.reloads()).toBe(0);
  });

  it("reloads once per set of values on a change", async () => {
    const page = host();
    const f = new FrameFollower(PREFERENCES, "/mod/", page.host);
    await f.open({ theme: "dark", lang: "es" });
    await f.change({ theme: "dark", lang: "es" });
    expect(page.reloads()).toBe(0);
    await f.change({ theme: "light", lang: "es" });
    expect(page.reloads()).toBe(1);
    await f.loaded({ theme: "light", lang: "es" });
    expect(page.reloads()).toBe(1);
    await f.change({ theme: "light", lang: "en" });
    expect(page.stored.lang).toBe("en-US");
    expect(page.reloads()).toBe(2);
  });

  it("retries a request not answered with success on each load, reloading once", async () => {
    const page = host([false, false, true, true]);
    const f = new FrameFollower(PREFERENCES, "/mod/", page.host);
    await f.open({ theme: "dark", lang: "es" });
    await f.loaded({ theme: "dark", lang: "es" });
    expect(page.reloads()).toBe(0);
    await f.loaded({ theme: "dark", lang: "es" });
    expect(page.reloads()).toBe(1);
    await f.loaded({ theme: "dark", lang: "es" });
    expect(page.calls).toHaveLength(3);
    expect(page.reloads()).toBe(1);
  });

  it("takes a redirect not followed as an answer", async () => {
    const page = host();
    page.host.fetch = (url: string, init: RequestInit) => {
      page.calls.push({ url, init });
      return Promise.resolve({ ok: false, type: "opaqueredirect" });
    };
    const lang: MenuFrame = {
      lang: { request: { method: "GET", path: "lang/{lang}" }, reload: true },
    };
    const f = new FrameFollower(lang, "/mod/", page.host);
    await f.open({ theme: "dark", lang: "es" });
    await f.loaded({ theme: "dark", lang: "es" });
    expect(page.calls).toHaveLength(1);
    expect(page.calls[0].init.body).toBeUndefined();
  });

  it("sends a frame's requests one after another", async () => {
    const page = host();
    const answers: (() => void)[] = [];
    page.host.fetch = (url: string, init: RequestInit) => {
      page.calls.push({ url, init });
      return new Promise((done) => answers.push(() => done({ ok: true })));
    };
    const both: MenuFrame = {
      theme: { request: { method: "PATCH", path: "api/prefs", body: { theme: "{theme}" } } },
      lang: { request: { method: "PATCH", path: "api/prefs", body: { language: "{lang}" } } },
    };
    const f = new FrameFollower(both, "/mod/", page.host);
    const opened = f.open({ theme: "light", lang: "es" });
    await Promise.resolve();
    await Promise.resolve();
    expect(page.calls).toHaveLength(1);
    answers.shift()?.();
    await new Promise((r) => setTimeout(r, 0));
    expect(page.calls).toHaveLength(2);
    answers.shift()?.();
    await opened;
    expect(page.calls.map((c) => JSON.parse(String(c.init.body)))).toEqual([
      { theme: "light" },
      { language: "es" },
    ]);
  });

  it("does nothing an entry did not declare", async () => {
    const page = host();
    const f = new FrameFollower({}, "/mod/", page.host);
    await f.open({ theme: "dark", lang: "es" });
    await f.change({ theme: "light", lang: "en" });
    expect(page.calls).toHaveLength(0);
    expect(page.stored).toEqual({});
    expect(page.reloads()).toBe(0);
  });
});

/** Web Locks stand-in shared by "tabs": exclusive per name, a wait ended by its signal. */
function fakeLocks() {
  const tails = new Map<string, Promise<unknown>>();
  const asked: string[] = [];
  const locks: LockRequester = {
    request(name, { signal }, callback) {
      asked.push(name);
      const before = tails.get(name) ?? Promise.resolve();
      let done!: () => void;
      const mine = new Promise<void>((r) => (done = r));
      tails.set(
        name,
        before.then(() => mine),
      );
      return new Promise<boolean>((resolve, reject) => {
        let waiting = true;
        signal.addEventListener("abort", () => {
          if (!waiting) return;
          waiting = false;
          // A wait given up lets the next one in once those before it end.
          void before.then(done);
          reject(new DOMException("aborted", "AbortError"));
        });
        void before.then(() => {
          if (!waiting) return;
          waiting = false;
          callback().then(resolve, reject).finally(done);
        });
      });
    },
  };
  /** Hold `name` until the returned function is called. */
  const hold = (name: string) => {
    let release!: () => void;
    void locks.request(
      name,
      { mode: "exclusive", signal: new AbortController().signal },
      () => new Promise<boolean>((r) => (release = () => r(true))),
    );
    return () => release();
  };
  return { locks, asked, hold };
}

/** A tab's page whose requests wait for `answer()`. */
function waitingHost(locks?: LockRequester) {
  const page = host();
  const answers: (() => void)[] = [];
  page.host.fetch = (url: string, init: RequestInit) => {
    page.calls.push({ url, init });
    return new Promise((done) => answers.push(() => done({ ok: true })));
  };
  return { ...page, host: { ...page.host, locks }, answer: () => answers.shift()?.() };
}

const THEME: MenuFrame = {
  theme: { request: { method: "PATCH", path: "api/prefs", body: { theme: "{theme}" } } },
};

const tick = () => new Promise((r) => setTimeout(r, 0));

describe("FrameFollower across tabs", () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  it("sends one app's requests from two tabs one after another", async () => {
    const { locks, asked } = fakeLocks();
    const a = waitingHost(locks);
    const b = waitingHost(locks);
    const first = new FrameFollower(THEME, "/grafana/", a.host, "observability").open({
      theme: "dark",
      lang: "es",
    });
    const second = new FrameFollower(THEME, "/grafana/", b.host, "observability").open({
      theme: "dark",
      lang: "es",
    });
    await tick();
    expect(asked).toEqual([lockName("observability"), lockName("observability")]);
    expect(a.calls.length + b.calls.length).toBe(1);
    a.answer();
    await tick();
    expect(b.calls).toHaveLength(1);
    b.answer();
    await Promise.all([first, second]);
  });

  it("does not hold one app's requests behind another's", async () => {
    const { locks } = fakeLocks();
    const a = waitingHost(locks);
    const b = waitingHost(locks);
    const first = new FrameFollower(THEME, "/grafana/", a.host, "observability").open({
      theme: "dark",
      lang: "es",
    });
    const second = new FrameFollower(THEME, "/bi/", b.host, "superset").open({
      theme: "dark",
      lang: "es",
    });
    await tick();
    expect(a.calls).toHaveLength(1);
    expect(b.calls).toHaveLength(1);
    a.answer();
    b.answer();
    await Promise.all([first, second]);
  });

  it("keeps each tab's own queue where the browser has no Web Locks", async () => {
    const a = waitingHost();
    const b = waitingHost();
    const both: MenuFrame = {
      ...THEME,
      lang: { request: { method: "PATCH", path: "api/prefs", body: { language: "{lang}" } } },
    };
    const first = new FrameFollower(both, "/grafana/", a.host, "observability").open({
      theme: "dark",
      lang: "es",
    });
    const second = new FrameFollower(THEME, "/grafana/", b.host, "observability").open({
      theme: "dark",
      lang: "es",
    });
    await tick();
    expect(a.calls).toHaveLength(1);
    expect(b.calls).toHaveLength(1);
    a.answer();
    b.answer();
    await tick();
    expect(a.calls).toHaveLength(2);
    a.answer();
    await Promise.all([first, second]);
  });

  it("sends without the lock once its wait runs out", async () => {
    vi.useFakeTimers();
    const { locks, hold } = fakeLocks();
    const release = hold(lockName("observability"));
    const a = waitingHost(locks);
    const opened = new FrameFollower(THEME, "/grafana/", a.host, "observability").open({
      theme: "dark",
      lang: "es",
    });
    await vi.advanceTimersByTimeAsync(LOCK_WAIT_MS - 1);
    expect(a.calls).toHaveLength(0);
    await vi.advanceTimersByTimeAsync(1);
    expect(a.calls).toHaveLength(1);
    a.answer();
    await opened;
    release();
  });

  it("sends without the lock when asking for it fails", async () => {
    const a = waitingHost({
      request: () => Promise.reject(new DOMException("denied", "SecurityError")),
    });
    const opened = new FrameFollower(THEME, "/grafana/", a.host, "observability").open({
      theme: "dark",
      lang: "es",
    });
    await tick();
    expect(a.calls).toHaveLength(1);
    a.answer();
    await opened;
  });
});
