import "./quality.css";
import { createResource, createSignal, For, Show, type Component, type JSX } from "solid-js";
import { useNavigate, useParams } from "@solidjs/router";
import { rulesApi } from "./api";
import {
  ADVISOR_KINDS,
  bodyOf,
  DIMENSIONS,
  emptyForm,
  EVERY,
  formOf,
  GOAL_KINDS,
  refusalOf,
  RULE_KINDS,
  type CampaignForm as Form,
} from "./campaigns";
import { campaignsApi } from "./campaignsApi";
import { QualityError } from "./apiCore";
import { t } from "./i18n";
import { LoadFailed, notify, warn } from "./Notify";

type Set = <K extends keyof Form>(key: K, value: Form[K]) => void;

const Field: Component<{ label: string; children: JSX.Element; hint?: string }> = (props) => (
  <label class="qd-field">
    <span>{props.label}</span>
    {props.children}
    <Show when={props.hint}>
      <small class="qd-hint">{props.hint}</small>
    </Show>
  </label>
);

const Choice: Component<{
  label: string;
  value: string;
  options: readonly string[];
  text: (o: string) => string;
  onChange: (v: string) => void;
}> = (props) => (
  <Field label={props.label}>
    <select value={props.value} onChange={(e) => props.onChange(e.currentTarget.value)}>
      <For each={props.options}>{(o) => <option value={o}>{props.text(o)}</option>}</For>
    </select>
  </Field>
);

/** A set of checkboxes over `options`, `chosen` ticked. */
const Ticks: Component<{
  legend: string;
  options: string[];
  chosen: string[];
  text?: (o: string) => string;
  onChange: (v: string[]) => void;
}> = (props) => (
  <fieldset class="qd-campaign-ticks">
    <legend>{props.legend}</legend>
    <For each={props.options}>
      {(o) => (
        <label>
          <input
            type="checkbox"
            checked={props.chosen.includes(o)}
            onChange={(e) =>
              props.onChange(
                e.currentTarget.checked
                  ? [...props.chosen, o]
                  : props.chosen.filter((x) => x !== o),
              )
            }
          />{" "}
          {props.text ? props.text(o) : o}
        </label>
      )}
    </For>
  </fieldset>
);

/** What it follows: rules, fields or dimensions; and whom: all, an office, a list. */
const Scope: Component<{ f: Form; set: Set; datasets: string[] }> = (props) => (
  <>
    <Ticks
      legend={t("quality:campaigns.datasets")}
      options={props.datasets}
      chosen={props.f.datasets}
      onChange={(v) => props.set("datasets", v)}
    />
    <Choice
      label={t("quality:campaigns.ruleKind")}
      value={props.f.ruleKind}
      options={RULE_KINDS}
      text={(o) => t(`quality:campaigns.ruleKinds.${o}`)}
      onChange={(v) => props.set("ruleKind", v as Form["ruleKind"])}
    />
    <Show
      when={props.f.ruleKind === "dimensions"}
      fallback={
        <Field
          label={t(`quality:campaigns.items.${props.f.ruleKind}`)}
          hint={t("quality:campaigns.listHint")}
        >
          <textarea
            rows={3}
            value={props.f.ruleItems}
            onInput={(e) => props.set("ruleItems", e.currentTarget.value)}
          />
        </Field>
      }
    >
      <Ticks
        legend={t("quality:campaigns.ruleKinds.dimensions")}
        options={[...DIMENSIONS]}
        chosen={props.f.dimensions}
        text={(o) => t(`quality:campaigns.dimension.${o}`)}
        onChange={(v) => props.set("dimensions", v)}
      />
    </Show>
    <Choice
      label={t("quality:campaigns.advisorKind")}
      value={props.f.advisorKind}
      options={ADVISOR_KINDS}
      text={(o) => t(`quality:campaigns.advisorKinds.${o}`)}
      onChange={(v) => props.set("advisorKind", v as Form["advisorKind"])}
    />
    <Show when={props.f.advisorKind === "office"}>
      <Field label={t("quality:campaigns.office")}>
        <input value={props.f.office} onInput={(e) => props.set("office", e.currentTarget.value)} />
      </Field>
    </Show>
    <Show when={props.f.advisorKind === "list"}>
      <Field label={t("quality:campaigns.advisors")} hint={t("quality:campaigns.listHint")}>
        <textarea
          rows={3}
          value={props.f.advisors}
          onInput={(e) => props.set("advisors", e.currentTarget.value)}
        />
      </Field>
    </Show>
  </>
);

/** When it runs, what it aims at, and how often it writes. */
const When: Component<{ f: Form; set: Set }> = (props) => (
  <>
    <Field label={t("quality:campaigns.startsOn")}>
      <input
        type="date"
        value={props.f.startsOn}
        onInput={(e) => props.set("startsOn", e.currentTarget.value)}
      />
    </Field>
    <Field label={t("quality:campaigns.endsOn")}>
      <input
        type="date"
        value={props.f.endsOn}
        onInput={(e) => props.set("endsOn", e.currentTarget.value)}
      />
    </Field>
    <Choice
      label={t("quality:campaigns.goal")}
      value={props.f.goalKind}
      options={GOAL_KINDS}
      text={(o) => t(`quality:campaigns.goals.${o}`)}
      onChange={(v) => props.set("goalKind", v as Form["goalKind"])}
    />
    <Field label={t("quality:campaigns.target")}>
      <input
        inputmode="decimal"
        value={props.f.target}
        onInput={(e) => props.set("target", e.currentTarget.value)}
      />
    </Field>
    <Choice
      label={t("quality:campaigns.every")}
      value={props.f.every}
      options={EVERY}
      text={(o) => t(`quality:campaigns.everys.${o}`)}
      onChange={(v) => props.set("every", v as Form["every"])}
    />
    <Show when={props.f.every === "weekly"}>
      <Field label={t("quality:campaigns.weeks")}>
        <input
          inputmode="numeric"
          value={props.f.weeks}
          onInput={(e) => props.set("weeks", e.currentTarget.value)}
        />
      </Field>
      <Choice
        label={t("quality:campaigns.weekday")}
        value={props.f.weekday}
        options={["1", "2", "3", "4", "5", "6", "7"]}
        text={(o) => t(`quality:campaigns.weekdays.${o}`)}
        onChange={(v) => props.set("weekday", v)}
      />
    </Show>
    <Field label={t("quality:campaigns.time")} hint={props.f.timezone}>
      <input
        type="time"
        value={props.f.time}
        onInput={(e) => props.set("time", e.currentTarget.value)}
      />
    </Field>
    <label>
      <input
        type="checkbox"
        checked={props.f.afterCut}
        onChange={(e) => props.set("afterCut", e.currentTarget.checked)}
      />{" "}
      {t("quality:campaigns.afterCut")}
    </label>
    <label>
      <input
        type="checkbox"
        checked={props.f.reminder}
        onChange={(e) => props.set("reminder", e.currentTarget.checked)}
      />{" "}
      {t("quality:campaigns.reminder")}
    </label>
    <Show when={props.f.reminder}>
      <Field label={t("quality:campaigns.reminderDays")}>
        <input
          inputmode="numeric"
          value={props.f.reminderDays}
          onInput={(e) => props.set("reminderDays", e.currentTarget.value)}
        />
      </Field>
    </Show>
  </>
);

/** A refusal of the API as a warning: its field, or that it failed. */
export function refused(err: unknown) {
  const code = err instanceof QualityError ? refusalOf(err.body) : undefined;
  if (code) warn(t(`quality:campaigns.refusal.${code}`));
  else notify(t("quality:common.loadError"), true);
}

/**
 * A campaign's draft (decision 0098, point 8), new or changed: its
 * datasets, rules and advisors, its dates, goal and schedule. The API
 * checks again and audits it; only a draft changes.
 */
export const CampaignFormPage: Component = () => {
  const params = useParams<{ id?: string }>();
  const navigate = useNavigate();
  const [f, setF] = createSignal<Form>(emptyForm());
  const [busy, setBusy] = createSignal(false);
  const set: Set = (key, value) => setF((x) => ({ ...x, [key]: value }));
  const [datasets] = createResource(async () =>
    (await rulesApi.datasets()).map((d) => d.name).sort(),
  );
  const [stored] = createResource(
    () => params.id,
    async (id) => {
      const view = await campaignsApi.read(id);
      setF(formOf(view.campaign));
      return view;
    },
  );
  const save = async () => {
    const out = bodyOf(f());
    if ("problem" in out) return warn(t(`quality:campaigns.problem.${out.problem}`));
    setBusy(true);
    try {
      const saved = params.id
        ? await campaignsApi.update(params.id, out.body)
        : await campaignsApi.create(out.body);
      notify(t("quality:campaigns.saved"));
      navigate(`/quality/campaigns/${saved.id}`);
    } catch (err) {
      refused(err);
    } finally {
      setBusy(false);
    }
  };
  return (
    <section class="feature qd-page qd-campaign-page">
      <header class="qd-head">
        <h1>{t(params.id ? "quality:campaigns.edit" : "quality:campaigns.new")}</h1>
      </header>
      <LoadFailed when={datasets.error ?? stored.error} />
      <form
        class="card qd-campaign-form"
        onSubmit={(e) => {
          e.preventDefault();
          void save();
        }}
      >
        <div class="qd-campaign-col">
          <h2>{t("quality:campaigns.scopeTitle")}</h2>
          <Field label={t("quality:campaigns.name")}>
            <input value={f().name} onInput={(e) => set("name", e.currentTarget.value)} />
          </Field>
          <Scope f={f()} set={set} datasets={datasets() ?? []} />
        </div>
        <div class="qd-campaign-col">
          <h2>{t("quality:campaigns.whenTitle")}</h2>
          <When f={f()} set={set} />
        </div>
        <button type="submit" class="fk-btn fk-btn--primary qd-campaign-save" disabled={busy()}>
          {t("quality:campaigns.saveDraft")}
        </button>
      </form>
    </section>
  );
};
