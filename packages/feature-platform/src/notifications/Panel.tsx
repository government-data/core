import { For, Show } from "solid-js";
import { A } from "@solidjs/router";
import { lang, locale } from "@knime-orchestador/i18n";
import { tr } from "../i18n";
import { ago, isRead, isStale, percent, type BellState, shown } from "./store";
import type { NotificationItem, Personal, Texts } from "./types";

type Item = NotificationItem & { personal: Personal };

/** The text in the page's language. */
export function inLang(t: Texts | null | undefined): string {
  if (!t) return "";
  return lang() === "en" ? t.en : t.es;
}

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

export interface PanelActions {
  read: (id: string) => void;
  dismiss: (id: string) => void;
  /** A link was followed: the panel closes. */
  follow: (id: string) => void;
}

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

function Title(props: { item: Item; actions: PanelActions }) {
  return (
    <Show
      when={props.item.link}
      fallback={<span class="notif-item__title">{inLang(props.item.title)}</span>}
    >
      {(link) => (
        <A
          class="notif-item__title notif-item__link"
          href={link()}
          onClick={() => props.actions.follow(props.item.id)}
        >
          {inLang(props.item.title)}
        </A>
      )}
    </Show>
  );
}

function Running(props: { item: Item; now: Date; actions: PanelActions }) {
  const pct = () => percent(props.item);
  const p = () => props.item.progress;
  return (
    <li class="notif-item" classList={{ "notif-item--unread": !isRead(props.item) }}>
      <div class="notif-item__body">
        <Title item={props.item} actions={props.actions} />
        <Show when={inLang(p()?.stage)}>
          {(stage) => <span class="notif-item__stage">{stage()}</span>}
        </Show>
        <div
          class="notif-progress"
          classList={{ "notif-progress--open": pct() === null }}
          role="progressbar"
          aria-label={inLang(props.item.title)}
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={pct() ?? undefined}
        >
          <span class="notif-progress__fill" style={{ width: `${pct() ?? 100}%` }} />
        </div>
        <span class="notif-item__meta">
          <Show when={p()?.step && p()?.steps}>
            {tr("platform:notifications.step", { step: p()?.step, steps: p()?.steps })}
            {" · "}
          </Show>
          <Show
            when={isStale(props.item, props.now)}
            fallback={
              <time datetime={props.item.updated_at}>
                {since(props.item.updated_at, props.now)}
              </time>
            }
          >
            <span class="notif-item__stale">
              {tr("platform:notifications.stale", { ago: since(props.item.updated_at, props.now) })}
            </span>
          </Show>
        </span>
        <Show when={inLang(props.item.detail)}>
          {(detail) => <p class="notif-item__detail">{detail()}</p>}
        </Show>
      </div>
      <ItemActions item={props.item} actions={props.actions} />
    </li>
  );
}

function Event(props: { item: Item; now: Date; actions: PanelActions }) {
  const state = () => props.item.state as keyof typeof ICON;
  return (
    <li class="notif-item" classList={{ "notif-item--unread": !isRead(props.item) }}>
      <span
        class={`notif-icon notif-icon--${state()}`}
        role="img"
        aria-label={tr(`platform:notifications.${state()}`)}
      >
        {ICON[state()]}
      </span>
      <div class="notif-item__body">
        <Title item={props.item} actions={props.actions} />
        <Show when={inLang(props.item.detail)}>
          {(detail) => <p class="notif-item__detail">{detail()}</p>}
        </Show>
        <time class="notif-item__meta" datetime={props.item.updated_at}>
          {since(props.item.updated_at, props.now)}
        </time>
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
  const lists = () => shown(props.state);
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
              <For each={lists().running}>
                {(item) => <Running item={item} now={props.now} actions={props.actions} />}
              </For>
            </ul>
          </Show>
          <Show when={lists().events.length > 0}>
            <h3 class="notif-panel__section">{tr("platform:notifications.events")}</h3>
            <ul class="notif-list">
              <For each={lists().events}>
                {(item) => <Event item={item} now={props.now} actions={props.actions} />}
              </For>
            </ul>
          </Show>
        </Show>
      </div>
    </div>
  );
}
