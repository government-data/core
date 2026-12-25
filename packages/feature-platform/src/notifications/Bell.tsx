import { createSignal, onCleanup, onMount, Show } from "solid-js";
import { onSignOut } from "@knime-orchestador/feature-kit";
import { tr } from "../i18n";
import { platformApi } from "../api";
import { Connection } from "./connection";
import { Panel, type PanelActions } from "./Panel";
import { dismiss, emptyBell, markRead, unreadCount } from "./store";
import "./bell.css";

function BellIcon() {
  return (
    <svg
      width="18"
      height="18"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      stroke-width="2"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
    >
      <path d="M6 8a6 6 0 0 1 12 0c0 7 3 9 3 9H3s3-2 3-9" />
      <path d="M10.3 21a1.94 1.94 0 0 0 3.4 0" />
    </svg>
  );
}

/** Window listeners: the person coming back wakes the stream; Esc and a
 * click outside close the panel. */
function listen(
  conn: Connection,
  panel: {
    close: () => void;
    isOpen: () => boolean;
    inside: (n: Node) => boolean;
    focusButton: () => void;
  },
) {
  const wake = () => conn.wake();
  const onVisible = () => {
    if (document.visibilityState === "visible") conn.wake();
  };
  const onDown = (e: MouseEvent) => {
    if (panel.isOpen() && !panel.inside(e.target as Node)) panel.close();
  };
  const onKey = (e: KeyboardEvent) => {
    if (e.key === "Escape" && panel.isOpen()) {
      panel.close();
      panel.focusButton();
    }
  };
  const win: [string, EventListener][] = [
    ["focus", wake],
    ["online", wake],
  ];
  const doc: [string, EventListener][] = [
    ["visibilitychange", onVisible],
    ["pointerdown", wake],
    ["mousedown", onDown as EventListener],
    ["keydown", onKey as EventListener],
  ];
  onMount(() => {
    void conn.start();
    for (const [t, l] of win) window.addEventListener(t, l);
    for (const [t, l] of doc) document.addEventListener(t, l);
  });
  onCleanup(() => {
    conn.stop();
    for (const [t, l] of win) window.removeEventListener(t, l);
    for (const [t, l] of doc) document.removeEventListener(t, l);
  });
}

/**
 * The bell in the shell's top bar (decision 0113): the person's
 * notifications, live over one stream; the panel lists what is under way and
 * what happened. No timers: the clock of "3 min ago" moves when something
 * comes or the panel is opened.
 */
export function NotificationsBell() {
  const [state, setState] = createSignal(emptyBell());
  const [open, setOpen] = createSignal(false);
  const [now, setNow] = createSignal(new Date());
  let ref: HTMLDivElement | undefined;
  let button: HTMLButtonElement | undefined;

  const conn = new Connection({
    // A 401 here ends the session in the shell (the API client says so).
    list: () => platformApi.notifications(),
    open: (url) => new EventSource(url, { withCredentials: true }),
    onState: (s) => {
      setNow(new Date());
      setState(s);
    },
  });

  listen(conn, {
    close: () => setOpen(false),
    isOpen: open,
    inside: (n) => !!ref?.contains(n),
    focusButton: () => button?.focus(),
  });
  onSignOut(() => conn.stop());

  const unread = () => unreadCount(state());

  const actions: PanelActions = {
    read: (id) => {
      conn.set(markRead(conn.current(), new Date(), [id]));
      void platformApi.readNotification(id).catch(() => undefined);
    },
    dismiss: (id) => {
      conn.set(dismiss(conn.current(), id, new Date()));
      void platformApi.dismissNotification(id).catch(() => undefined);
    },
    follow: (id) => {
      setOpen(false);
      actions.read(id);
    },
  };
  const readAll = () => {
    conn.set(markRead(conn.current(), new Date()));
    void platformApi.readAllNotifications().catch(() => undefined);
  };

  const label = () =>
    unread() > 0
      ? tr("platform:notifications.labelUnread", { count: unread() })
      : tr("platform:notifications.label");

  return (
    <div class="notif" ref={ref}>
      <button
        ref={button}
        type="button"
        class="notif__button"
        aria-label={label()}
        title={label()}
        aria-haspopup="dialog"
        aria-expanded={open()}
        onClick={() => {
          setNow(new Date());
          setOpen((o) => !o);
        }}
      >
        <BellIcon />
        <Show when={unread() > 0}>
          <span class="notif__badge" aria-hidden="true">
            {unread() > 99 ? "99+" : unread()}
          </span>
        </Show>
      </button>
      <Show when={open()}>
        <Panel
          state={state()}
          now={now()}
          unread={unread()}
          actions={actions}
          readAll={readAll}
          close={() => {
            setOpen(false);
            button?.focus();
          }}
        />
      </Show>
    </div>
  );
}
