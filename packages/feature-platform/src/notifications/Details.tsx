import { For, Show } from "solid-js";
import { useNavigate } from "@solidjs/router";
import { lang, locale } from "@knime-orchestador/i18n";
import { tr } from "../i18n";
import { factsOf, viewLink } from "./expand";
import { percent } from "./store";
import type { NotificationItem, Personal, Texts } from "./types";

/** An opened notification's parts (decision 0113): all it says, in place. */

type Item = NotificationItem & { personal: Personal };

/** What a panel's entry may do. */
export interface PanelActions {
  read: (id: string) => void;
  dismiss: (id: string) => void;
  /** "View" was chosen: the panel closes (its link is followed). */
  follow: (id: string) => void;
}

/** The text in the page's language. */
export function inLang(t: Texts | null | undefined): string {
  if (!t) return "";
  return lang() === "en" ? t.en : t.es;
}

/** «24 dic 2026, 10:05», in the page's language and the browser's zone. */
function when(iso: string): string {
  return new Intl.DateTimeFormat(locale(), { dateStyle: "medium", timeStyle: "short" }).format(
    new Date(iso),
  );
}

export function ProgressBar(props: { item: Item }) {
  const pct = () => percent(props.item);
  return (
    <span
      class="notif-progress"
      classList={{ "notif-progress--open": pct() === null }}
      role="progressbar"
      aria-label={inLang(props.item.title)}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={pct() ?? undefined}
    >
      <span class="notif-progress__fill" style={{ width: `${pct() ?? 100}%` }} />
    </span>
  );
}

export function StepCount(props: { item: Item }) {
  const p = () => props.item.progress;
  return (
    <Show when={p()?.step && p()?.steps}>
      {tr("platform:notifications.step", { step: p()?.step, steps: p()?.steps })}
    </Show>
  );
}

/** What an opened notification shows: all of it, and "View" when it has a link. */
export function Details(props: { item: Item; id: string; actions: PanelActions }) {
  const navigate = useNavigate();
  const p = () => props.item.progress;
  return (
    <div class="notif-item__details" id={props.id}>
      <Show when={p() && props.item.state === "running"}>
        <div class="notif-item__progress">
          <Show when={inLang(p()?.stage)}>
            {(stage) => <span class="notif-item__stage">{stage()}</span>}
          </Show>
          <ProgressBar item={props.item} />
          <span class="notif-item__meta">
            <StepCount item={props.item} />
          </span>
        </div>
      </Show>
      <Show when={inLang(props.item.detail)}>
        {(detail) => <p class="notif-item__full">{detail()}</p>}
      </Show>
      <dl class="notif-facts">
        <For each={factsOf(props.item)}>
          {(fact) => (
            <div class="notif-facts__row">
              <dt>{inLang(fact.label)}</dt>
              <dd>{fact.value}</dd>
            </div>
          )}
        </For>
        <div class="notif-facts__row">
          <dt>{tr("platform:notifications.started")}</dt>
          <dd>
            <time datetime={props.item.created_at}>{when(props.item.created_at)}</time>
          </dd>
        </div>
        <div class="notif-facts__row">
          <dt>{tr("platform:notifications.changed")}</dt>
          <dd>
            <time datetime={props.item.updated_at}>{when(props.item.updated_at)}</time>
          </dd>
        </div>
        <div class="notif-facts__row">
          <dt>{tr("platform:notifications.producer")}</dt>
          <dd>{props.item.producer}</dd>
        </div>
      </dl>
      <Show when={viewLink(props.item)}>
        {(link) => (
          <div class="notif-item__view-row">
            <button
              type="button"
              class="notif-item__view"
              onClick={() => {
                props.actions.follow(props.item.id);
                navigate(link());
              }}
            >
              {tr("platform:notifications.view")}
            </button>
          </div>
        )}
      </Show>
    </div>
  );
}
