import { For, Show, type Component } from "solid-js";
import { formatDateTime, formatNumber } from "@knime-orchestador/i18n";
import { datasetOf, kindOf, labelOf, type AuditEvent } from "./audit";
import { t } from "./i18n";

const when = (e: AuditEvent) => formatDateTime(e.occurred_at_epoch * 1000);
const dash = (v?: string | null) => v || "—";
/** Who did it: the account or service account, else the email entered. */
const who = (e: AuditEvent) => e.actor ?? e.email_attempted ?? "—";

/** The events (decision 0092): one row each; its details open below it. */
export const EventsTable: Component<{ events: AuditEvent[] }> = (props) => (
  <table class="table">
    <thead>
      <tr>
        <th>{t("settings:audit.col.time")}</th>
        <th>{t("settings:audit.col.event")}</th>
        <th>{t("settings:audit.col.who")}</th>
        <th>{t("settings:audit.col.action")}</th>
        <th>{t("settings:audit.col.resource")}</th>
        <th>{t("settings:audit.col.dataset")}</th>
        <th>{t("settings:audit.col.job")}</th>
        <th>{t("settings:audit.col.ip")}</th>
      </tr>
    </thead>
    <tbody>
      <For each={props.events}>
        {(e) => (
          <tr>
            <td class="table__muted">{when(e)}</td>
            <td>
              <details>
                <summary>{labelOf("type", e.event_type)}</summary>
                <div class="table__muted">
                  {t("settings:audit.detail.userAgent")}: {dash(e.user_agent)}
                </div>
                <Show when={e.email_attempted}>
                  {(email) => (
                    <div class="table__muted">
                      {t("settings:audit.detail.emailAttempted")}: {email()}
                    </div>
                  )}
                </Show>
              </details>
            </td>
            <td>{who(e)}</td>
            <td class="st-mono">{dash(e.action)}</td>
            <td class="st-mono">{dash(e.resource)}</td>
            <td>{dash(datasetOf(e.resource))}</td>
            <td class="st-mono table__muted">{dash(e.job_id)}</td>
            <td class="table__muted">{e.ip}</td>
          </tr>
        )}
      </For>
    </tbody>
  </table>
);

/** The views of values (decision 0069): why, and what was shown; never a value. */
export const ViewsTable: Component<{ events: AuditEvent[] }> = (props) => (
  <table class="table">
    <thead>
      <tr>
        <th>{t("settings:audit.col.time")}</th>
        <th>{t("settings:audit.col.who")}</th>
        <th>{t("settings:audit.col.kind")}</th>
        <th>{t("settings:audit.col.purpose")}</th>
        <th>{t("settings:audit.col.reference")}</th>
        <th>{t("settings:audit.col.rows")}</th>
        <th>{t("settings:audit.col.fields")}</th>
        <th>{t("settings:audit.col.resource")}</th>
      </tr>
    </thead>
    <tbody>
      <For each={props.events}>
        {(e) => (
          <tr>
            <td class="table__muted">{when(e)}</td>
            <td>{who(e)}</td>
            <td>{labelOf("kind", kindOf(e.resource))}</td>
            <td>{e.purpose ? labelOf("purpose", e.purpose) : t("settings:audit.notRecorded")}</td>
            <td>{dash(e.reference)}</td>
            <td>{e.rows_shown == null ? "—" : formatNumber(e.rows_shown)}</td>
            <td class="st-mono">{dash(e.fields_shown?.join(", "))}</td>
            <td class="st-mono">{dash(e.resource)}</td>
          </tr>
        )}
      </For>
    </tbody>
  </table>
);

/**
 * The reads of silver through Trino (decision 0089): whose query, which
 * dataset, the query's id, its rows and columns, and its statement's
 * digest; never the statement or a value. No reason is asked.
 */
export const SilverReadsTable: Component<{ events: AuditEvent[] }> = (props) => (
  <table class="table">
    <thead>
      <tr>
        <th>{t("settings:audit.col.time")}</th>
        <th>{t("settings:audit.col.who")}</th>
        <th>{t("settings:audit.col.dataset")}</th>
        <th>{t("settings:audit.col.query")}</th>
        <th>{t("settings:audit.col.rows")}</th>
        <th>{t("settings:audit.col.columns")}</th>
        <th>{t("settings:audit.col.digest")}</th>
      </tr>
    </thead>
    <tbody>
      <For each={props.events}>
        {(e) => (
          <tr>
            <td class="table__muted">{when(e)}</td>
            <td>{who(e)}</td>
            <td>{dash(datasetOf(e.resource))}</td>
            <td class="st-mono">{dash(e.reference)}</td>
            <td>{e.rows_shown == null ? "—" : formatNumber(e.rows_shown)}</td>
            <td class="st-mono">{dash(e.fields_shown?.join(", "))}</td>
            <td class="st-mono" title={e.statement_digest ?? undefined}>
              {e.statement_digest ? `${e.statement_digest.slice(0, 12)}…` : "—"}
            </td>
          </tr>
        )}
      </For>
    </tbody>
  </table>
);
