import "./quality.css";
import { createEffect, createResource, createSignal, For, Show, type Component } from "solid-js";
import { ConfirmDialog, Status } from "@knime-orchestador/feature-kit/ui";
import { rulesApi } from "./api";
import { refused, Scope, When, type Set } from "./CampaignForm";
import {
  nameOf,
  bodyOf,
  emptyForm,
  formOf,
  type ApprovalOut,
  type Campaign,
  type CampaignOut,
  type CampaignForm as Form,
  type CampaignTab,
  type CampaignView,
} from "./campaigns";
import { campaignsApi } from "./campaignsApi";
import { t } from "./i18n";
import { LoadFailed, notify, warn } from "./Notify";
import { Tabs } from "./Tabs";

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
  const dims = c.rules.dimensions ?? [];
  const rules = dims.length
    ? dims.map((d) => t(`quality:campaigns.dimension.${d}`)).join(", ")
    : t("quality:campaigns.allDimensions");
  const a = c.advisors;
  const advisors =
    a.kind === "all"
      ? t("quality:campaigns.advisorKinds.all")
      : a.kind === "office"
        ? `${t("quality:campaigns.office")}: ${a.office}`
        : t("quality:campaigns.listCount", { count: a.advisors.length });
  return [`${t("quality:campaigns.rulesFollowed")}: ${rules}`, advisors];
};

/** Its state, dates, goal, schedule and scope, in a few lines. */
const Summary: Component<{ c: CampaignOut }> = (props) => (
  <div class="qd-campaign-summary">
    <Status
      tone={props.c.state === "draft" ? "neutral" : "good"}
      label={t(`quality:campaigns.states.${props.c.state}`)}
    />
    <p>{`${props.c.starts_on} → ${props.c.ends_on} · ${goalText(props.c.goal)}`}</p>
    <p>{scheduleText(props.c.schedule)}</p>
    <p class="qd-mono">{props.c.datasets.join(", ")}</p>
    <For each={scopeText(props.c)}>{(line) => <p class="qd-hint">{line}</p>}</For>
    <Show when={props.c.approved_by}>
      <p class="qd-hint">{t("quality:campaigns.approvedBy", { at: props.c.approved_at ?? "" })}</p>
    </Show>
  </div>
);

/** The notifications' counts and the advisors not notified, with why. */
const Deliveries: Component<{ v: CampaignView }> = (props) => (
  <div class="qd-campaign-summary">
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
    rules: a.rules,
    advisors: a.advisors,
    reachable: a.reachable,
    invite: a.to_invite,
    missing: a.not_notified.length,
  });

/** The draft's fields of the scope or the schedule tab; read only unless editable. */
const Fields: Component<{
  tab: CampaignTab;
  f: Form;
  set: Set;
  datasets: string[];
  disabled: boolean;
  approved: boolean;
}> = (props) => (
  <>
    <Show when={props.approved}>
      <p class="qd-hint">{t("quality:campaigns.readOnly")}</p>
    </Show>
    <fieldset class="qd-campaign-fields" disabled={props.disabled}>
      <Show when={props.tab === "scope"} fallback={<When f={props.f} set={props.set} />}>
        <label class="qd-field">
          <span>{t("quality:campaigns.name")}</span>
          <input value={props.f.name} onInput={(e) => props.set("name", e.currentTarget.value)} />
        </label>
        <label class="qd-field">
          <span>{t("quality:campaigns.nameEn")}</span>
          <input
            value={props.f.nameEn}
            placeholder={t("quality:campaigns.nameEnHint")}
            onInput={(e) => props.set("nameEn", e.currentTarget.value)}
          />
        </label>
        <Scope f={props.f} set={props.set} datasets={props.datasets} />
      </Show>
    </fieldset>
  </>
);

/** Delete (a stored draft), close, save the draft, approve (a stored draft). */
const Actions: Component<{
  stored: boolean;
  editable: boolean;
  busy: boolean;
  onDelete: () => void;
  onClose: () => void;
  onApprove: () => void;
}> = (props) => (
  <footer class="qd-campaign-actions">
    <Show when={props.stored && props.editable}>
      <button
        type="button"
        class="fk-btn qd-campaign-delete"
        disabled={props.busy}
        onClick={() => props.onDelete()}
      >
        {t("quality:campaigns.delete")}
      </button>
    </Show>
    <button type="button" class="fk-btn" onClick={() => props.onClose()}>
      {t("quality:campaigns.back")}
    </button>
    <Show when={props.editable}>
      <button
        type="submit"
        class="fk-btn"
        classList={{ "fk-btn--primary": !props.stored }}
        disabled={props.busy}
      >
        {t("quality:campaigns.saveDraft")}
      </button>
    </Show>
    <Show when={props.stored && props.editable}>
      <button
        type="button"
        class="fk-btn fk-btn--primary"
        disabled={props.busy}
        onClick={() => props.onApprove()}
      >
        {t("quality:campaigns.approve")}
      </button>
    </Show>
  </footer>
);

/** Its tabs: a new draft has no summary nor notifications yet. */
const tabsOf = (stored: boolean) => [
  ...(stored ? [{ id: "summary", label: t("quality:campaigns.summaryTab") }] : []),
  { id: "scope", label: t("quality:campaigns.scopeTitle") },
  { id: "when", label: t("quality:campaigns.whenTitle") },
  ...(stored ? [{ id: "deliveries", label: t("quality:campaigns.deliveries") }] : []),
];

/** Approving (what it does, said first) and deleting (the draft's name), confirmed. */
const Confirms: Component<{
  approval?: ApprovalOut;
  /** The draft's name while asked to delete it. */
  deleting?: string;
  busy: boolean;
  onCancel: () => void;
  onApprove: () => void;
  onDelete: () => void;
}> = (props) => (
  <>
    <ConfirmDialog
      open={!!props.approval}
      title={t("quality:campaigns.approveTitle")}
      message={props.approval ? approvalText(props.approval) : ""}
      confirmLabel={t("quality:campaigns.approve")}
      pending={props.busy}
      onCancel={() => props.onCancel()}
      onConfirm={() => props.onApprove()}
    />
    <ConfirmDialog
      open={props.deleting !== undefined}
      title={t("quality:campaigns.deleteTitle")}
      message={t("quality:campaigns.deleteText", { name: props.deleting ?? "" })}
      confirmLabel={t("quality:campaigns.delete")}
      pending={props.busy}
      onCancel={() => props.onCancel()}
      onConfirm={() => props.onDelete()}
    />
  </>
);

/** Runs `run` busy, a refusal said as a warning. */
const busyWhile = (setBusy: (b: boolean) => void) => async (run: () => Promise<void>) => {
  setBusy(true);
  try {
    await run();
  } catch (err) {
    refused(err);
  } finally {
    setBusy(false);
  }
};

/**
 * A campaign in the campaigns' dialog (decision 0098, rulings 5 to 7), by tabs:
 * a new one has its scope and schedule; a stored one also its summary and
 * its notifications. A draft is changed, deleted or approved here (a
 * steward approves after reading how many advisors it notifies and
 * accounts it invites); an approved one only reads. The API checks again
 * and audits it.
 */
export const CampaignEditor: Component<{
  /** None: a new draft. */
  id?: string;
  tab?: CampaignTab;
  /** Holds `quality:EditRules`. */
  editor: boolean;
  /** Back to the list. */
  onClose: () => void;
  /** Saved (its id), approved, or deleted (no id): the list reads again. */
  onChanged: (saved?: string) => void;
}> = (props) => {
  const [tab, setTab] = createSignal<CampaignTab>(props.tab ?? (props.id ? "summary" : "scope"));
  const [f, setF] = createSignal<Form>(emptyForm());
  const [busy, setBusy] = createSignal(false);
  const [asking, setAsking] = createSignal<ApprovalOut>();
  const [deleting, setDeleting] = createSignal(false);
  const set: Set = (key, value) => setF((x) => ({ ...x, [key]: value }));
  const [datasets] = createResource(async () =>
    (await rulesApi.datasets()).map((d) => d.name).sort(),
  );
  const [view, { refetch }] = createResource(() => props.id, campaignsApi.read);
  createEffect(() => {
    const v = view();
    if (v) setF(formOf(v.campaign));
  });
  const stored = () => view()?.campaign;
  const draft = () => !props.id || stored()?.state === "draft";
  const editable = () => props.editor && draft();
  const act = busyWhile(setBusy);
  const save = () => {
    const out = bodyOf(f());
    if ("problem" in out) return warn(t(`quality:campaigns.problem.${out.problem}`));
    return act(async () => {
      const saved = props.id
        ? await campaignsApi.update(props.id, out.body)
        : await campaignsApi.create(out.body);
      notify(t("quality:campaigns.saved"));
      if (props.id) void refetch();
      props.onChanged(saved.id);
    });
  };
  const ask = () => act(async () => void setAsking(await campaignsApi.approval(props.id!)));
  const approve = () =>
    act(async () => {
      await campaignsApi.approve(props.id!);
      setAsking(undefined);
      notify(t("quality:campaigns.approved"));
      void refetch();
      props.onChanged(props.id);
    });
  const remove = () =>
    act(async () => {
      await campaignsApi.remove(props.id!);
      setDeleting(false);
      props.onChanged();
    });
  return (
    <div class="qd-campaign-editor">
      <LoadFailed when={datasets.error ?? view.error} />
      <Tabs
        tabs={tabsOf(!!props.id)}
        current={tab()}
        onChoose={(id) => setTab(id as CampaignTab)}
      />
      <form
        class="qd-campaign-dialog"
        onSubmit={(e) => {
          e.preventDefault();
          if (editable()) void save();
        }}
      >
        <div class="qd-campaign-panel" role="tabpanel">
          <Show when={tab() === "summary" && view()}>{(v) => <Summary c={v().campaign} />}</Show>
          <Show when={tab() === "deliveries" && view()}>{(v) => <Deliveries v={v()} />}</Show>
          <Show when={tab() === "scope" || tab() === "when"}>
            <Fields
              approved={!draft()}
              tab={tab()}
              f={f()}
              set={set}
              datasets={datasets() ?? []}
              disabled={!editable() || busy()}
            />
          </Show>
        </div>
        <Actions
          stored={!!props.id}
          editable={editable()}
          busy={busy()}
          onDelete={() => setDeleting(true)}
          onClose={props.onClose}
          onApprove={ask}
        />
      </form>
      <Confirms
        approval={asking()}
        deleting={deleting() ? (stored() ? nameOf(stored()!) : "") : undefined}
        busy={busy()}
        onCancel={() => {
          setAsking(undefined);
          setDeleting(false);
        }}
        onApprove={approve}
        onDelete={remove}
      />
    </div>
  );
};
