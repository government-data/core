import "./quality.css";
import { createMemo, createResource, For, Show, type Component } from "solid-js";
import { A, useNavigate, useParams } from "@solidjs/router";
import { Status } from "@knime-orchestador/feature-kit/ui";
import { may, me } from "./api";
import { CampaignDialog, goalText } from "./CampaignDialog";
import { dialogOf } from "./campaigns";
import { campaignsApi } from "./campaignsApi";
import { t } from "./i18n";
import { LoadFailed } from "./Notify";

/**
 * The campaigns (decision 0098, point 8), in Rules: each with its state,
 * dates and goal, the newest first. A new draft, and each campaign, open in
 * a dialog over the list (`CampaignDialog`), its path kept in the address
 * (`/quality/campaigns/new`, `/<id>`, `/<id>/edit`) so the explorer's menu
 * and links land on it.
 */
export const CampaignsPage: Component = () => {
  const params = useParams<{ rest?: string }>();
  const navigate = useNavigate();
  const [all, { refetch }] = createResource(campaignsApi.list);
  const [who] = createResource(me);
  const editor = () => may(who(), "quality:EditRules");
  // Opened anew only when the campaign changes, not on every path.
  const dialog = createMemo(() => dialogOf(params.rest), undefined, {
    equals: (a, b) => a?.id === b?.id && !!a === !!b,
  });
  const close = () => navigate("/quality/campaigns");
  return (
    <section class="feature qd-page">
      <header class="qd-head">
        <div>
          <h1>{t("quality:campaigns.title")}</h1>
          <p class="qd-hint">{t("quality:campaigns.subtitle")}</p>
        </div>
        <Show when={editor()}>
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
      <Show when={dialog()} keyed>
        {(d) => (
          <Show when={d.id || editor()}>
            <CampaignDialog
              id={d.id}
              tab={d.tab}
              editor={editor()}
              onClose={close}
              onChanged={(saved) => {
                void refetch();
                if (!saved) close();
                else if (saved !== d.id) navigate(`/quality/campaigns/${saved}`);
              }}
            />
          </Show>
        )}
      </Show>
    </section>
  );
};
