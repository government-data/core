import "./quality.css";
import { createMemo, createResource, Show, type Component } from "solid-js";
import { useNavigate, useParams } from "@solidjs/router";
import { may, me } from "./api";
import { dialogOf } from "./campaigns";
import { CampaignList, CampaignsDialog, type CampaignPane } from "./CampaignsDialog";
import { campaignsApi } from "./campaignsApi";
import { t } from "./i18n";
import { LoadFailed } from "./Notify";

/** The dialog's first pane for the path's rest: `new`, `<id>` or `<id>/edit`. */
const paneOf = (rest: string | undefined): CampaignPane | undefined => {
  const d = dialogOf(rest);
  if (!d) return undefined;
  return d.id ? { kind: "open", id: d.id, tab: d.tab } : { kind: "new" };
};

/**
 * The campaigns (decision 0098, point 8), in Rules: the list, and over it
 * the campaigns' dialog (`CampaignsDialog`) when the path names one
 * (`/quality/campaigns/new`, `/<id>`, `/<id>/edit`), so links land on it.
 */
export const CampaignsPage: Component = () => {
  const params = useParams<{ rest?: string }>();
  const navigate = useNavigate();
  const [all, { refetch }] = createResource(campaignsApi.list);
  const [who] = createResource(me);
  const editor = () => may(who(), "quality:EditRules");
  // Opened anew only when the path names another campaign.
  const pane = createMemo(() => paneOf(params.rest), undefined, {
    equals: (a, b) =>
      a?.kind === b?.kind && (a as { id?: string })?.id === (b as { id?: string })?.id,
  });
  return (
    <section class="feature qd-page">
      <header class="qd-head">
        <div>
          <h1>{t("quality:campaigns.title")}</h1>
          <p class="qd-hint">{t("quality:campaigns.subtitle")}</p>
        </div>
        <Show when={editor()}>
          <button
            type="button"
            class="fk-btn fk-btn--primary"
            onClick={() => navigate("/quality/campaigns/new")}
          >
            {t("quality:campaigns.new")}
          </button>
        </Show>
      </header>
      <LoadFailed when={all.error} />
      <Show when={all()}>
        {(out) => (
          <div class="card">
            <CampaignList
              campaigns={out().campaigns}
              editor={editor()}
              onOpen={(id) => navigate(`/quality/campaigns/${id}`)}
              onDeleted={() => void refetch()}
            />
          </div>
        )}
      </Show>
      <Show when={pane()} keyed>
        {(p) => (
          <CampaignsDialog
            initial={p}
            onClose={() => navigate("/quality/campaigns")}
            onChanged={() => void refetch()}
          />
        )}
      </Show>
    </section>
  );
};
