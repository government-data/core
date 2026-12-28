import { createSignal, For, Show } from "solid-js";
import { locale } from "@knime-orchestador/i18n";
import { tr } from "../i18n";
import { Details, inLang, ProgressBar, StepCount, type PanelActions } from "./Details";
import { stillOpen, toggle } from "./expand";
import { ago, isRead, isStale, type BellState, shown } from "./store";
import type { NotificationItem, Personal } from "./types";

type Item = NotificationItem & { personal: Personal };

/** «hace 3 min» / «3 min ago», in the page's language. */
function since(iso: string, now: Date): string {
  const { value, unit } = ago(iso, now);
  const units = { s: "second", min: "minute", h: "hour", d: "day" } as const;
  return new Intl.RelativeTimeFormat(locale(), { numeric: "auto", style: "short" }).format(
    -value,
    units[unit],
  );
}

const ICON: Record<Exclude<NotificationItem["state"], "running">, string> = {
  done: "✓",
  failed: "!",
  notice: "i",
};

function ItemActions(props: { item: Item; actions: PanelActions }) {
  return (
    <div class="notif-item__actions">
      <Show when={!isRead(props.item)}>
        <button
          type="button"
          class="notif-item__action"
          title={tr("platform:notifications.markRead")}
          aria-label={`${tr("platform:notifications.markRead")}: ${inLang(props.item.title)}`}
          onClick={() => props.actions.read(props.item.id)}
        >
          <span aria-hidden="true">●</span>
        </button>
      </Show>
      <button
        type="button"
        class="notif-item__action"
        title={tr("platform:notifications.dismiss")}
        aria-label={`${tr("platform:notifications.dismiss")}: ${inLang(props.item.title)}`}
        onClick={() => props.actions.dismiss(props.item.id)}
      >
        <span aria-hidden="true">×</span>
      </button>
    </div>
  );
}

/** How long ago, or "no news since" for a running one without news. */
function Ago(props: { item: Item; now: Date }) {
  return (
    <Show
      when={isStale(props.item, props.now)}
      fallback={
        <time datetime={props.item.updated_at}>{since(props.item.updated_at, props.now)}</time>
      }
    >
      <span class="notif-item__stale">
        {tr("platform:notifications.stale", { ago: since(props.item.updated_at, props.now) })}
      </span>
    </Show>
  );
}

/** One notification: its header opens it in place; opened, all of it. */
function Entry(props: {
  item: Item;
  now: Date;
  actions: PanelActions;
  open: boolean;
  toggle: (id: string) => void;
}) {
  const state = () => props.item.state;
  const detailsId = () => `notif-details-${props.item.id}`;
  return (
    <li
      class="notif-item"
      classList={{ "notif-item--unread": !isRead(props.item), "notif-item--open": props.open }}
    >
      <Show when={state() !== "running"}>
        <span
          class={`notif-icon notif-icon--${state()}`}
          role="img"
          aria-label={tr(`platform:notifications.${state()}`)}
        >
          {ICON[state() as keyof typeof ICON]}
        </span>
      </Show>
      <div class="notif-item__body">
        <button
          type="button"
          class="notif-item__toggle"
          aria-expanded={props.open}
          aria-controls={detailsId()}
          onClick={() => props.toggle(props.item.id)}
        >
          <span class="notif-item__title">{inLang(props.item.title)}</span>
          <Show when={!props.open && state() === "running"}>
            <Show when={inLang(props.item.progress?.stage)}>
              {(stage) => <span class="notif-item__stage">{stage()}</span>}
            </Show>
            <ProgressBar item={props.item} />
          </Show>
          <Show when={!props.open && inLang(props.item.detail)}>
            {(detail) => <span class="notif-item__detail">{detail()}</span>}
          </Show>
          <span class="notif-item__meta">
            <Show when={!props.open && state() === "running" && props.item.progress?.steps}>
              <StepCount item={props.item} />
              {" · "}
            </Show>
            <Ago item={props.item} now={props.now} />
          </span>
        </button>
        <Show when={props.open}>
          <Details item={props.item} id={detailsId()} actions={props.actions} />
        </Show>
      </div>
      <ItemActions item={props.item} actions={props.actions} />
    </li>
  );
}

/** The bell's panel: what is under way, then what happened. */
export function Panel(props: {
  state: BellState;
  now: Date;
  unread: number;
  actions: PanelActions;
  readAll: () => void;
  close: () => void;
}) {
  // Entries are keyed by id, not by the item: an update (read, a new stage)
  // keeps the entry's DOM, so its button keeps the focus.
  const lists = () => shown(props.state);
  const [chosen, setChosen] = createSignal<string | null>(null);
  const open = () =>
    stillOpen(
      chosen(),
      [...lists().running, ...lists().events].map((i) => i.id),
    );
  const onToggle = (id: string) => {
    const next = toggle(open(), id);
    setChosen(next.open);
    const item = props.state.items[id];
    if (next.opened && item && !isRead(item)) props.actions.read(id);
  };
  const empty = () => lists().running.length === 0 && lists().events.length === 0;
  return (
    <div class="notif-panel" role="dialog" aria-label={tr("platform:notifications.title")}>
      <header class="notif-panel__head">
        <h2 class="notif-panel__title">{tr("platform:notifications.title")}</h2>
        <Show when={props.unread > 0}>
          <button type="button" class="notif-panel__read-all" onClick={() => props.readAll()}>
            {tr("platform:notifications.readAll")}
          </button>
        </Show>
        <button
          type="button"
          class="notif-item__action"
          aria-label={tr("platform:notifications.close")}
          onClick={() => props.close()}
        >
          <span aria-hidden="true">×</span>
        </button>
      </header>
      <div class="notif-panel__body">
        <Show
          when={!empty()}
          fallback={<p class="notif-panel__empty">{tr("platform:notifications.empty")}</p>}
        >
          <Show when={lists().running.length > 0}>
            <h3 class="notif-panel__section">{tr("platform:notifications.running")}</h3>
            <ul class="notif-list">
              <For each={lists().running.map((i) => i.id)}>
                {(id) => (
                  <Entry
                    item={props.state.items[id]!}
                    now={props.now}
                    actions={props.actions}
                    open={open() === id}
                    toggle={onToggle}
                  />
                )}
              </For>
            </ul>
          </Show>
          <Show when={lists().events.length > 0}>
            <h3 class="notif-panel__section">{tr("platform:notifications.events")}</h3>
            <ul class="notif-list">
              <For each={lists().events.map((i) => i.id)}>
                {(id) => (
                  <Entry
                    item={props.state.items[id]!}
                    now={props.now}
                    actions={props.actions}
                    open={open() === id}
                    toggle={onToggle}
                  />
                )}
              </For>
            </ul>
          </Show>
        </Show>
      </div>
    </div>
  );
}

export { inLang, type PanelActions };
