import "./quality.css";
import { createResource, For, Show, type Component } from "solid-js";
import { A } from "@solidjs/router";
import { Status } from "@knime-orchestador/feature-kit/ui";
import { may, me } from "./api";
import { campaignsApi } from "./campaignsApi";
import { goalText } from "./CampaignPage";
import { t } from "./i18n";
import { LoadFailed } from "./Notify";

/**
 * The campaigns (decision 0098, point 8), in Rules: each with its state,
 * dates and goal, the newest first; a new draft from here, for whoever
 * edits rules. Each opens its
 * view, where a steward approves it.
 */
export const CampaignsPage: Component = () => {
  const [all] = createResource(campaignsApi.list);
  const [who] = createResource(me);
  return (
    <section class="feature qd-page">
      <header class="qd-head">
        <div>
          <h1>{t("quality:campaigns.title")}</h1>
          <p class="qd-hint">{t("quality:campaigns.subtitle")}</p>
        </div>
        <Show when={may(who(), "quality:EditRules")}>
          <A class="fk-btn fk-btn--primary" href="/quality/campaigns/new">
            {t("quality:campaigns.new")}
          </A>
        </Show>
      </header>
      <LoadFailed when={all.error} />
      <Show when={all()}>
        {(out) => (
          <div class="card">
            <Show
              when={out().campaigns.length}
              fallback={<p class="qd-hint">{t("quality:campaigns.none")}</p>}
            >
              <table class="table qd-table">
                <thead>
                  <tr>
                    <th>{t("quality:campaigns.name")}</th>
                    <th>{t("quality:campaigns.state")}</th>
                    <th>{t("quality:campaigns.dates")}</th>
                    <th>{t("quality:campaigns.goal")}</th>
                    <th>{t("quality:campaigns.datasets")}</th>
                  </tr>
                </thead>
                <tbody>
                  <For each={out().campaigns}>
                    {(c) => (
                      <tr>
                        <td>
                          <A class="qd-link" href={`/quality/campaigns/${c.id}`}>
                            {c.name}
                          </A>
                        </td>
                        <td>
                          <Status
                            tone={c.state === "approved" ? "good" : "neutral"}
                            label={t(`quality:campaigns.states.${c.state}`)}
                          />
                        </td>
                        <td>{`${c.starts_on} → ${c.ends_on}`}</td>
                        <td>{goalText(c.goal)}</td>
                        <td class="qd-mono">{c.datasets.join(", ")}</td>
                      </tr>
                    )}
                  </For>
                </tbody>
              </table>
            </Show>
          </div>
        )}
      </Show>
    </section>
  );
};
