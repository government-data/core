import { applyEvent, fromList, type BellState } from "./store";
import type { NotificationItem, NotificationsList } from "./types";

/** The part of `EventSource` the bell uses (a fake one in the tests). */
export interface StreamLike {
  readonly readyState: number;
  addEventListener(type: string, listener: (event: MessageEvent) => void): void;
  onerror: ((event: Event) => void) | null;
  close(): void;
}

export interface ConnectionDeps {
  /** `GET /notifications`. */
  list: () => Promise<NotificationsList>;
  /** Opens the stream at `url`. */
  open: (url: string) => StreamLike;
  /** The bell's state changed. */
  onState: (state: BellState) => void;
}

/** `EventSource.CLOSED`: the browser will not reconnect by itself. */
const CLOSED = 2;

/** The stream's address, resuming after `lastEventId`. */
export function streamUrl(lastEventId: number): string {
  return `/api/notifications/stream?after=${Math.max(0, Math.trunc(lastEventId))}`;
}

/**
 * The bell's connection: the list once, then the live stream from where the
 * list ended. The browser's `EventSource` reconnects by itself after a cut
 * (it sends the last event id, the server replays what came after). When it
 * gives up (a 401 once the session ended, a 502 while the API restarts) the
 * bell is quiet until the person comes back ({@link Connection.wake}: on
 * focus, a click, the tab shown again): no timers of its own (the session
 * guard's rule, 2026-12-21).
 */
export class Connection {
  private state: BellState = { items: {}, lastEventId: 0 };
  private stream: StreamLike | null = null;
  private starting = false;

  constructor(private readonly deps: ConnectionDeps) {}

  current(): BellState {
    return this.state;
  }

  /** Replace the state (the person read or dismissed something here). */
  set(state: BellState) {
    this.state = state;
    this.deps.onState(state);
  }

  /** Read the list and open the stream after it. */
  async start(): Promise<void> {
    if (this.starting) return;
    this.starting = true;
    try {
      this.set(fromList(await this.deps.list()));
      this.stream?.close();
      this.stream = this.deps.open(streamUrl(this.state.lastEventId));
      this.stream.addEventListener("notification", (e) => this.onNotification(e));
      this.stream.addEventListener("refresh", () => void this.refresh());
    } catch {
      // No list (no session, the API restarting): the next wake tries again.
      this.stream = null;
    } finally {
      this.starting = false;
    }
  }

  /** The person is back: if the stream gave up, start again. */
  wake() {
    if (!this.stream || this.stream.readyState === CLOSED) void this.start();
  }

  stop() {
    this.stream?.close();
    this.stream = null;
  }

  private onNotification(event: MessageEvent) {
    try {
      const item = JSON.parse(String(event.data)) as NotificationItem;
      this.set(applyEvent(this.state, item));
    } catch {
      // An event this page does not understand is left out.
    }
  }

  /** Read the list again, keeping the stream open. */
  private async refresh() {
    try {
      const list = await this.deps.list();
      const lastEventId = Math.max(this.state.lastEventId, list.last_event_id);
      this.set({ ...fromList(list), lastEventId });
    } catch {
      // Kept as it was; the next event or wake brings it up to date.
    }
  }
}
