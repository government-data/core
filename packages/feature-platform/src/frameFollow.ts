/**
 * How a framed module follows Government Data's theme and language, as its menu
 * entry declares it (`frame`, checked by the core): for each, the shell's
 * value mapped to the module's, the storage keys of this origin written with
 * it, one request under the module's route, and whether the frame reloads.
 * Nothing here names a module: it only does what an entry declares.
 */
import { frameBase } from "./appFramePath";

/** One of the shell's settings, as a module follows it. */
export interface Follow {
  values?: Record<string, string>;
  storage?: Record<string, string>;
  request?: { method: string; path: string; body?: Record<string, string> };
  reload?: boolean;
}

/** The entry's `frame`: how it follows the theme and the language. */
export interface MenuFrame {
  theme?: Follow;
  lang?: Follow;
}

/** The shell's values now ("auto" resolved to the system's theme). */
export interface Settings {
  theme: "light" | "dark";
  lang: string;
}

type Kind = keyof Settings;
const KINDS: Kind[] = ["theme", "lang"];

/** How long a request may take before the frame opens anyway. */
export const REQUEST_TIMEOUT_MS = 2000;

/**
 * How long a request waits for its app's lock before it is sent without it.
 * Each holder lets go within its own request's timeout, so only a holder
 * that does not answer keeps another waiting this long.
 */
export const LOCK_WAIT_MS = 5000;

const METHODS = new Set(["GET", "PUT", "PATCH", "POST"]);
const CORE_KEYS = new Set(["starlight-theme", "orq.lang"]);

/** The module's value for the shell's `value` of a setting. */
function mapped(follow: Follow, value: string): string {
  return follow.values?.[value] ?? value;
}

/** `template` with its `{<kind>}` placeholder as `value`. */
export function fill(template: string, kind: Kind, value: string): string {
  return template.split(`{${kind}}`).join(value);
}

/** A storage key a module may write: its own, never the core's. */
export function isModuleKey(key: string): boolean {
  return /^[A-Za-z0-9_.:-]{1,64}$/.test(key) && !CORE_KEYS.has(key) && !key.startsWith("qd.");
}

/**
 * The request's address: the entry's route base and `path` (relative, with
 * its placeholder filled and the value encoded), never outside that base.
 * `undefined` for a path that would leave it.
 */
export function requestUrl(
  entry: string,
  path: string,
  kind: Kind,
  value: string,
): string | undefined {
  if (!entry.startsWith("/") || entry.startsWith("//")) return undefined;
  if (!path || path.startsWith("/") || path.includes("//")) return undefined;
  if (!/^[A-Za-z0-9\-._~/?=&+,{}]+$/.test(path)) return undefined;
  if (path.split(/[/?]/).includes("..")) return undefined;
  const filled = fill(path, kind, encodeURIComponent(value));
  if (/[{}]/.test(filled)) return undefined;
  const base = frameBase(entry);
  const url = `${base}${filled}`;
  try {
    const at = new URL(url, "http://shell.invalid");
    if (at.origin !== "http://shell.invalid" || !at.pathname.startsWith(base)) return undefined;
  } catch {
    return undefined;
  }
  return url;
}

/** What a follower needs from the page, given so tests run without one. */
export interface FollowerHost {
  fetch: (url: string, init: RequestInit) => Promise<{ ok: boolean; type?: string }>;
  setItem: (key: string, value: string) => void;
  reload: () => void;
  /** The browser's Web Locks (`navigator.locks`), shared by its tabs; absent where it has none. */
  locks?: LockRequester;
}

/** The part of the Web Locks API a follower uses. */
export interface LockRequester {
  request(
    name: string,
    options: { mode: "exclusive"; signal: AbortSignal },
    callback: () => Promise<boolean>,
  ): Promise<boolean>;
}

/** The lock an app's preference requests are sent under, in every tab. */
export function lockName(app: string): string {
  return `qd-frame-follow:${app}`;
}

/** The settings as one key: a frame reloads at most once per key. */
function keyOf(s: Settings): string {
  return `${s.theme}|${s.lang}`;
}

/**
 * One frame's following: it writes the declared storage and runs the
 * declared request before the frame's first load, on every change of the
 * shell's settings and, for a request not yet answered with success, on
 * each of the frame's loads; it reloads the frame at most once per set of
 * values.
 */
export class FrameFollower {
  private applied: Partial<Record<Kind, string>> = {};
  /** The settings whose request has not yet been answered with success. */
  private pending = new Set<Kind>();
  private reloadedFor: string | undefined;
  /**
   * The frame's requests, one after another: a module may keep both
   * settings in one record that each request reads and writes whole, and
   * two at once would each write over the other's value.
   */
  private queue: Promise<unknown> = Promise.resolve();

  /** `app`: the module's name, whose lock its requests take in every tab. */
  constructor(
    private readonly frame: MenuFrame,
    private readonly entry: string,
    private readonly host: FollowerHost,
    private readonly app?: string,
  ) {}

  /** Before the frame's first load: storage and requests, no reload. */
  async open(s: Settings): Promise<void> {
    await Promise.all(KINDS.map((k) => this.apply(k, s)));
  }

  /** The shell's settings changed: apply what changed, then reload if asked. */
  async change(s: Settings): Promise<void> {
    const changed = KINDS.filter((k) => this.applied[k] !== s[k]);
    if (!changed.length) return;
    await Promise.all(changed.map((k) => this.apply(k, s)));
    if (changed.some((k) => this.frame[k]?.reload)) this.reloadOnce(s);
  }

  /** The frame loaded: retry a request not yet successful; reload once on success. */
  async loaded(s: Settings): Promise<void> {
    const retry = [...this.pending];
    if (!retry.length) return;
    const ok = await Promise.all(retry.map((k) => this.request(k, s)));
    if (retry.some((k, i) => ok[i] && this.frame[k]?.reload)) this.reloadOnce(s);
  }

  private reloadOnce(s: Settings) {
    const key = keyOf(s);
    if (this.reloadedFor === key) return;
    this.reloadedFor = key;
    this.host.reload();
  }

  private async apply(kind: Kind, s: Settings): Promise<void> {
    this.applied[kind] = s[kind];
    const follow = this.frame[kind];
    if (!follow) return;
    const value = mapped(follow, s[kind]);
    for (const [key, template] of Object.entries(follow.storage ?? {})) {
      if (!isModuleKey(key)) continue;
      try {
        this.host.setItem(key, fill(template, kind, value));
      } catch {
        // Without storage the module keeps its own.
      }
    }
    await this.request(kind, s);
  }

  /** Run `kind`'s request for `s` after the frame's earlier ones; whether it succeeded. */
  private request(kind: Kind, s: Settings): Promise<boolean> {
    const run = this.queue.then(() => this.locked(() => this.send(kind, s)));
    this.queue = run.catch(() => undefined);
    return run;
  }

  /**
   * `send` under the app's lock, so no two tabs send the app's requests at
   * once (a module may insert its record twice on two first requests). A
   * lock not granted within `LOCK_WAIT_MS`, or a browser without Web Locks,
   * sends it without: the setting is followed late rather than not at all.
   */
  private locked(send: () => Promise<boolean>): Promise<boolean> {
    const locks = this.host.locks;
    if (!locks || !this.app) return send();
    const abort = new AbortController();
    const timer = setTimeout(() => abort.abort(), LOCK_WAIT_MS);
    let granted = false;
    const held = () => {
      granted = true;
      clearTimeout(timer);
      return send();
    };
    try {
      return locks
        .request(lockName(this.app), { mode: "exclusive", signal: abort.signal }, held)
        .catch((e: unknown) => {
          clearTimeout(timer);
          if (granted) throw e;
          return send();
        });
    } catch {
      clearTimeout(timer);
      return send();
    }
  }

  private async send(kind: Kind, s: Settings): Promise<boolean> {
    const follow = this.frame[kind];
    const request = follow?.request;
    if (!follow || !request) return false;
    const value = mapped(follow, s[kind]);
    const url = requestUrl(this.entry, request.path, kind, value);
    if (!url || !METHODS.has(request.method)) return false;
    const init: RequestInit = {
      method: request.method,
      credentials: "same-origin",
      redirect: "manual",
    };
    if (request.body && request.method !== "GET") {
      const body = Object.fromEntries(
        Object.entries(request.body).map(([k, t]) => [k, fill(t, kind, value)]),
      );
      init.body = JSON.stringify(body);
      init.headers = { "Content-Type": "application/json" };
    }
    const abort = new AbortController();
    const timer = setTimeout(() => abort.abort(), REQUEST_TIMEOUT_MS);
    try {
      const r = await this.host.fetch(url, { ...init, signal: abort.signal });
      // A redirect not followed (a module that answers with one) is an
      // answer too; a 401 before its sign-in ends is not.
      const ok = r.ok || r.type === "opaqueredirect";
      if (ok) this.pending.delete(kind);
      else this.pending.add(kind);
      return ok;
    } catch {
      this.pending.add(kind);
      return false;
    } finally {
      clearTimeout(timer);
    }
  }
}
