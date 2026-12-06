import "./settings.css";
import { createEffect, createSignal, For, on, Show, type Component } from "solid-js";
import { Dynamic } from "solid-js/web";
import { useSearchParams } from "@solidjs/router";
import { SettingsApiError } from "./api";
import {
  auditApi,
  auditQuery,
  NO_FILTERS,
  PAGE,
  SILVER_READ,
  VIEWED,
  type AuditEvent,
  type AuditFilters,
} from "./audit";
import { AuditFilterForm } from "./AuditFilters";
import { EventsTable, SilverReadsTable, ViewsTable } from "./AuditTables";
import { SectionHeader } from "./common";
import { t } from "./i18n";

type Table = Component<{ events: AuditEvent[] }>;

interface Tab {
  key: "events" | "personal-data" | "silver-reads";
  label: string;
  /** The event type the tab is about, if it fixes one. */
  fixedType?: string;
  intro?: string;
  table: Table;
}

const TABS: Tab[] = [
  { key: "events", label: "settings:audit.tab.events", table: EventsTable },
  {
    key: "personal-data",
    label: "settings:audit.tab.personalData",
    fixedType: VIEWED,
    intro: "settings:audit.personalDataIntro",
    table: ViewsTable,
  },
  {
    key: "silver-reads",
    label: "settings:audit.tab.silverReads",
    fixedType: SILVER_READ,
    intro: "settings:audit.silverReadsIntro",
    table: SilverReadsTable,
  },
];

/**
 * One tab's list: its filters, the first page of events they keep, and
 * **More** for the next while a page came full. A newer read wins over an
 * older one still answering.
 */
const AuditList: Component<{ tab: Tab }> = (props) => {
  const [filters, setFilters] = createSignal<AuditFilters>(NO_FILTERS);
  const [events, setEvents] = createSignal<AuditEvent[]>([]);
  const [loading, setLoading] = createSignal(true);
  const [error, setError] = createSignal("");
  const [full, setFull] = createSignal(false);
  let asked = 0;

  const load = async (before?: string) => {
    const mine = ++asked;
    setLoading(true);
    setError("");
    try {
      const query = auditQuery(filters(), new Date(), { fixedType: props.tab.fixedType, before });
      const page = await auditApi.list(query);
      if (mine !== asked) return;
      setEvents(before ? [...events(), ...page] : page);
      setFull(page.length === PAGE);
    } catch (e) {
      if (mine !== asked) return;
      setError(e instanceof SettingsApiError ? e.message : t("settings:audit.loadError"));
    } finally {
      if (mine === asked) setLoading(false);
    }
  };
  createEffect(on(filters, () => void load()));

  return (
    <div class="st-panel">
      <Show when={props.tab.intro}>{(intro) => <p class="st-panel__intro">{t(intro())}</p>}</Show>
      <AuditFilterForm value={filters()} withType={!props.tab.fixedType} onChange={setFilters} />
      <Show when={error()}>
        <p class="st-notice st-notice--error">{error()}</p>
      </Show>
      <div class="card">
        <Show
          when={events().length > 0}
          fallback={
            <p class="table__muted">
              {loading() ? t("settings:audit.loading") : t("settings:audit.empty")}
            </p>
          }
        >
          <Dynamic component={props.tab.table} events={events()} />
        </Show>
      </div>
      <Show when={full() && events().length > 0}>
        <div class="st-actions">
          <button
            type="button"
            class="fk-btn"
            disabled={loading()}
            onClick={() => void load(events()[events().length - 1]?.id)}
          >
            {t("settings:audit.more")}
          </button>
        </div>
      </Show>
    </div>
  );
};

/**
 * Settings → Audit (decision 0092): the audit log and the views of personal
 * data, each in its tab, for whoever may do `admin:ViewAudit`, which the API
 * checks. The chosen tab stays in the URL (`?tab=`).
 */
export const AuditPage: Component = () => {
  const [params, setParams] = useSearchParams<{ tab?: string }>();
  const current = () => TABS.find((tab) => tab.key === params.tab) ?? TABS[0];
  return (
    <section class="feature">
      <SectionHeader title={t("settings:audit.title")} subtitle={t("settings:audit.subtitle")} />
      <div class="st-tabs" role="tablist">
        <For each={TABS}>
          {(tab) => (
            <button
              type="button"
              role="tab"
              class="st-tabs__tab"
              aria-selected={current().key === tab.key}
              onClick={() => setParams({ tab: tab.key }, { replace: true })}
            >
              {t(tab.label)}
            </button>
          )}
        </For>
      </div>
      <div role="tabpanel">
        <Show when={current()} keyed>
          {(tab) => <AuditList tab={tab} />}
        </Show>
      </div>
    </section>
  );
};
