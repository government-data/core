/**
 * The session guard: when the person comes back to the page (the tab shown
 * again, the window focused, a click or a key), the shell tells, with no
 * request, whether the session may have lapsed meanwhile; only then it asks
 * the server once (`GET /auth/session`, which does not use the session) and,
 * if it is gone, goes to sign in and back to this page afterwards.
 *
 * Nothing runs on a timer: no polling, no interval (the user's ruling of
 * 2026-12-21). What it knows of the session:
 * - the absolute end and the idle window, from the server's answer at start
 *   (and after each confirmation);
 * - the last request any tab saw answered (`SESSION_USED_KEY` in this site's
 *   `localStorage`, written by the API client), so one tab's work keeps the
 *   others from asking.
 * A request it did not see (a module's own, in a frame) only makes it ask
 * once when it need not: the server's answer then sets the facts right.
 */

/** Where the last answered request is kept: the API client's key, the same name. */
export const SESSION_USED_KEY = "qd.session.used";

/** What the shell knows of the session's ends, in this browser's clock (ms). */
export interface SessionFacts {
  /** When the session ends however much it is used. */
  absoluteAt: number;
  /** How long it may sit unused. */
  idleMs: number;
}

/** The server's answer of `GET /auth/session` (the fields this reads). */
export interface SessionStatusAnswer {
  active: boolean;
  idle_left_secs: number;
  absolute_left_secs: number;
  idle_timeout_secs: number;
}

/**
 * Whether the session may have lapsed at `now`: past its absolute end, or
 * unused (as far as this browser saw) for its idle window. Without a known
 * last use, only the absolute end counts.
 */
export function sessionLapsed(
  facts: SessionFacts,
  lastUsed: number | undefined,
  now: number,
): boolean {
  if (now >= facts.absoluteAt) return true;
  return lastUsed !== undefined && now >= lastUsed + facts.idleMs;
}

/**
 * The facts in this browser's clock from the server's answer read at `now`:
 * the ends counted from the seconds left (no trust in the two clocks
 * agreeing), and the session's last use as the server saw it.
 */
export function factsFrom(
  answer: SessionStatusAnswer,
  now: number,
): { facts: SessionFacts; lastUsed: number } {
  const idleMs = answer.idle_timeout_secs * 1000;
  return {
    facts: { absoluteAt: now + answer.absolute_left_secs * 1000, idleMs },
    lastUsed: now - Math.max(0, idleMs - answer.idle_left_secs * 1000),
  };
}

/** The events that mean "the person is back": what the guard listens to. */
export const RETURN_EVENTS = ["visibilitychange", "focus", "pointerdown", "keydown"] as const;

/** Whether an event of `type` means the person is back (a tab shown, not hidden). */
export function isReturn(type: string, visibility: string | undefined): boolean {
  if (type === "visibilitychange") return visibility === "visible";
  return (RETURN_EVENTS as readonly string[]).includes(type);
}

/** How long after a failed request (not a 401: the network, a restart) the guard may ask again. */
export const RETRY_AFTER_FAILURE_MS = 15_000;

/** What the guard needs, injected (tests give their own). */
export interface GuardDeps {
  /** The session's status: the answer, `null` for 401; throws on anything else. */
  status: () => Promise<SessionStatusAnswer | null>;
  /** The session is gone: to sign in (the shell's 401 handler). */
  expired: () => void;
  now?: () => number;
  /** The last use kept by any tab, and a way to keep one. */
  lastUsed?: () => number | undefined;
  noteUsed?: (at: number) => void;
}

/** The guard's state and decision, free of the DOM (tested on its own). */
export class SessionGuard {
  private facts: SessionFacts | undefined;
  private asking = false;
  private failedAt: number | undefined;
  private done = false;

  constructor(private readonly deps: GuardDeps) {}

  private now(): number {
    return this.deps.now?.() ?? Date.now();
  }

  /** Read the facts once (at start): one request, none after unless needed. */
  start(): Promise<void> {
    return this.ask();
  }

  /** An event of `type` happened: asks the server only when the session may have lapsed. */
  onEvent(type: string, visibility?: string): Promise<void> | undefined {
    if (this.done || this.asking || !isReturn(type, visibility)) return undefined;
    const now = this.now();
    if (this.facts) {
      if (!sessionLapsed(this.facts, this.deps.lastUsed?.(), now)) return undefined;
    }
    if (this.failedAt !== undefined && now - this.failedAt < RETRY_AFTER_FAILURE_MS) {
      return undefined;
    }
    return this.ask();
  }

  private async ask(): Promise<void> {
    this.asking = true;
    try {
      const answer = await this.deps.status();
      const now = this.now();
      if (!answer || !answer.active) {
        this.done = true;
        this.deps.expired();
        return;
      }
      const { facts, lastUsed } = factsFrom(answer, now);
      this.facts = facts;
      this.failedAt = undefined;
      this.deps.noteUsed?.(lastUsed);
    } catch {
      this.failedAt = this.now();
    } finally {
      this.asking = false;
    }
  }
}

/** The last answered request any tab kept, if any. */
export function keptSessionUse(): number | undefined {
  try {
    const value = Number(window.localStorage.getItem(SESSION_USED_KEY));
    return value > 0 ? value : undefined;
  } catch {
    return undefined;
  }
}

/** Keep `at` as the session's last use, unless a later one is kept. */
export function keepSessionUse(at: number): void {
  try {
    const before = Number(window.localStorage.getItem(SESSION_USED_KEY));
    if (!(before > at)) window.localStorage.setItem(SESSION_USED_KEY, String(at));
  } catch {
    // Storage refused: the guard asks the server when in doubt.
  }
}

/** The running guard (one per page), for the windows of its frames. */
let running: SessionGuard | undefined;

/** Listen in `win` (the page's, or a same-origin frame's) for the person coming back. */
export function watchSessionIn(win: Window): () => void {
  const handler = (event: Event) => {
    let visibility: string | undefined;
    try {
      visibility = win.document.visibilityState;
    } catch {
      visibility = undefined;
    }
    void running?.onEvent(event.type, visibility);
  };
  const options: AddEventListenerOptions = { passive: true, capture: true };
  const stops: (() => void)[] = [];
  try {
    for (const type of RETURN_EVENTS) {
      const target: EventTarget = type === "visibilitychange" ? win.document : win;
      target.addEventListener(type, handler, options);
      stops.push(() => target.removeEventListener(type, handler, options));
    }
  } catch {
    // Another origin's frame: its events are not ours to hear.
  }
  return () => stops.forEach((stop) => stop());
}

/**
 * Start the guard on this page (the shell, once a session is in force).
 * Returns what stops it.
 */
export function startSessionGuard(deps: GuardDeps): () => void {
  const guard = new SessionGuard({
    lastUsed: keptSessionUse,
    noteUsed: keepSessionUse,
    ...deps,
  });
  running = guard;
  void guard.start();
  const stop = watchSessionIn(window);
  return () => {
    stop();
    if (running === guard) running = undefined;
  };
}
