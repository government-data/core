import "./quality.css";
import { createResource, createSignal, For, Show, type Component } from "solid-js";
import { A, useNavigate, useParams } from "@solidjs/router";
import { ConfirmDialog, Status } from "@knime-orchestador/feature-kit/ui";
import { refused } from "./CampaignForm";
import { type ApprovalOut, type Campaign, type CampaignView } from "./campaigns";
import { campaignsApi } from "./campaignsApi";
import { t } from "./i18n";
import { LoadFailed, notify } from "./Notify";

/** "Close 80 % of the findings open at the start", "A score of at least 95". */
export const goalText = (goal: Campaign["goal"]) =>
  t(`quality:campaigns.goalText.${goal.kind}`, { target: goal.target });

/** How often it writes, and its options. */
const scheduleText = (s: Campaign["schedule"]) => {
  const parts = [
    s.every === "weekly"
      ? t("quality:campaigns.weeklyText", {
          count: s.weeks ?? 1,
          weekday: t(`quality:campaigns.weekdays.${s.weekday ?? 1}`),
        })
      : t(`quality:campaigns.everys.${s.every}`),
    `${s.time} (${s.timezone ?? ""})`,
  ];
  if (s.after_cut) parts.push(t("quality:campaigns.afterCut"));
  if (s.reminder_days != null) {
    parts.push(t("quality:campaigns.reminderText", { count: s.reminder_days }));
  }
  return parts.join(" · ");
};

const scopeText = (c: Campaign) => {
  const r = c.rules;
  const rules = r.kind === "rules" ? r.rules : r.kind === "fields" ? r.fields : r.dimensions;
  const a = c.advisors;
  const advisors =
    a.kind === "all"
      ? t("quality:campaigns.advisorKinds.all")
      : a.kind === "office"
        ? `${t("quality:campaigns.office")}: ${a.office}`
        : t("quality:campaigns.listCount", { count: a.advisors.length });
  return [`${t(`quality:campaigns.ruleKinds.${r.kind}`)}: ${rules.join(", ")}`, advisors];
};

/** The notifications' counts and the advisors not notified, with why. */
const Deliveries: Component<{ v: CampaignView }> = (props) => (
  <div class="card">
    <h2>{t("quality:campaigns.deliveries")}</h2>
    <p>
      <For each={["sent", "queued", "bounced", "failed", "not_notified"] as const}>
        {(k) => (
          <span class="qd-campaign-count">
            {t(`quality:campaigns.count.${k}`)}: <strong>{props.v.deliveries[k]}</strong>
          </span>
        )}
      </For>
    </p>
    <p class="qd-hint">
      {t("quality:campaigns.summary", {
        sends: props.v.sends,
        advisors: props.v.advisors,
        invited: props.v.invited,
      })}
    </p>
    <Show when={props.v.not_notified.length}>
      <h3>{t("quality:campaigns.notNotified")}</h3>
      <ul class="qd-campaign-list">
        <For each={props.v.not_notified}>
          {(n) => (
            <li>
              <span class="qd-mono">{n.advisor}</span> —{" "}
              {t(`quality:campaigns.reasons.${n.reason}`)}
            </li>
          )}
        </For>
      </ul>
    </Show>
  </div>
);

/** What approving does, said before it is done. */
const approvalText = (a: ApprovalOut) =>
  t("quality:campaigns.approvalText", {
    advisors: a.advisors,
    reachable: a.reachable,
    invite: a.to_invite,
    missing: a.not_notified.length,
  });

/**
 * One campaign (decision 0098, rulings 5 to 7): its scope, dates, goal
 * and schedule, its notifications' counts and the advisors it does not
 * notify. A draft is changed or deleted here, and approved by a steward
 * after reading how many advisors it notifies and accounts it invites.
 */
export const CampaignPage: Component = () => {
  const params = useParams<{ id: string }>();
  const navigate = useNavigate();
  const [view, { mutate }] = createResource(() => params.id, campaignsApi.read);
  const [asking, setAsking] = createSignal<ApprovalOut>();
  const [busy, setBusy] = createSignal(false);
  const act = async (run: () => Promise<void>) => {
    setBusy(true);
    try {
      await run();
    } catch (err) {
      refused(err);
    } finally {
      setBusy(false);
    }
  };
  const ask = () => act(async () => void setAsking(await campaignsApi.approval(params.id)));
  const approve = () =>
    act(async () => {
      mutate(await campaignsApi.approve(params.id));
      setAsking(undefined);
      notify(t("quality:campaigns.approved"));
    });
  const remove = () =>
    act(async () => {
      await campaignsApi.remove(params.id);
      navigate("/quality/campaigns");
    });
  return (
    <section class="feature qd-page">
      <LoadFailed when={view.error} />
      <Show when={view()}>
        {(v) => {
          const c = () => v().campaign;
          const draft = () => c().state === "draft";
          return (
            <>
              <header class="qd-head">
                <div>
                  <h1>{c().name}</h1>
                  <Status
                    tone={draft() ? "neutral" : "good"}
                    label={t(`quality:campaigns.states.${c().state}`)}
                  />
                </div>
                <Show when={draft()}>
                  <div>
                    <A class="fk-btn" href={`/quality/campaigns/${c().id}/edit`}>
                      {t("quality:campaigns.edit")}
                    </A>{" "}
                    <button type="button" class="fk-btn" disabled={busy()} onClick={remove}>
                      {t("quality:campaigns.delete")}
                    </button>{" "}
                    <button
                      type="button"
                      class="fk-btn fk-btn--primary"
                      disabled={busy()}
                      onClick={ask}
                    >
                      {t("quality:campaigns.approve")}
                    </button>
                  </div>
                </Show>
              </header>
              <div class="card">
                <p>{`${c().starts_on} → ${c().ends_on} · ${goalText(c().goal)}`}</p>
                <p>{scheduleText(c().schedule)}</p>
                <p class="qd-mono">{c().datasets.join(", ")}</p>
                <For each={scopeText(c())}>{(line) => <p class="qd-hint">{line}</p>}</For>
                <Show when={c().approved_by}>
                  <p class="qd-hint">
                    {t("quality:campaigns.approvedBy", { at: c().approved_at ?? "" })}
                  </p>
                </Show>
              </div>
              <Deliveries v={v()} />
              <ConfirmDialog
                open={!!asking()}
                title={t("quality:campaigns.approveTitle")}
                message={asking() ? approvalText(asking()!) : ""}
                confirmLabel={t("quality:campaigns.approve")}
                pending={busy()}
                onCancel={() => setAsking(undefined)}
                onConfirm={approve}
              />
            </>
          );
        }}
      </Show>
    </section>
  );
};
