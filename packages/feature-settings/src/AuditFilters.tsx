import { For, Show, type Component } from "solid-js";
import { EVENT_TYPES, labelOf, PERIODS, type AuditFilters, type Period } from "./audit";
import { Field } from "./common";
import { t } from "./i18n";

/**
 * The audit pages' filters (decision 0092): the period, the event type
 * (unless the tab fixes it), who and a part of the resource. Each change is
 * handed back whole.
 */
export const AuditFilterForm: Component<{
  value: AuditFilters;
  withType: boolean;
  onChange: (next: AuditFilters) => void;
}> = (props) => {
  const set = <K extends keyof AuditFilters>(key: K, v: AuditFilters[K]) =>
    props.onChange({ ...props.value, [key]: v });
  return (
    <form class="st-form" onSubmit={(e) => e.preventDefault()}>
      <div class="st-row">
        <Field label={t("settings:audit.filter.period")}>
          <select
            value={props.value.period}
            onChange={(e) => set("period", e.currentTarget.value as Period)}
          >
            <For each={PERIODS}>
              {(p) => <option value={p}>{t(`settings:audit.filter.${p}`)}</option>}
            </For>
          </select>
        </Field>
        <Show when={props.value.period === "custom"}>
          <Field label={t("settings:audit.filter.from")}>
            <input
              type="date"
              value={props.value.from}
              onChange={(e) => set("from", e.currentTarget.value)}
            />
          </Field>
          <Field label={t("settings:audit.filter.to")}>
            <input
              type="date"
              value={props.value.to}
              onChange={(e) => set("to", e.currentTarget.value)}
            />
          </Field>
        </Show>
        <Show when={props.withType}>
          <Field label={t("settings:audit.filter.type")}>
            <select value={props.value.type} onChange={(e) => set("type", e.currentTarget.value)}>
              <option value="">{t("settings:audit.filter.allTypes")}</option>
              <For each={EVENT_TYPES}>
                {(type) => <option value={type}>{labelOf("type", type)}</option>}
              </For>
            </select>
          </Field>
        </Show>
      </div>
      <div class="st-row">
        <Field label={t("settings:audit.filter.who")} hint={t("settings:audit.filter.whoHint")}>
          <input
            type="search"
            value={props.value.who}
            onChange={(e) => set("who", e.currentTarget.value)}
          />
        </Field>
        <Field
          label={t("settings:audit.filter.resource")}
          hint={t("settings:audit.filter.resourceHint")}
        >
          <input
            type="search"
            value={props.value.resource}
            onChange={(e) => set("resource", e.currentTarget.value)}
          />
        </Field>
      </div>
    </form>
  );
};
