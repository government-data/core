import { For, Show, type Component } from "solid-js";
import { createStore } from "solid-js/store";
import { configurationApi, type StagedView } from "./configurationApi";
import { useStep } from "./configurationStep";
import { Field, NoticeBox, SecretInput, Toggle } from "./common";
import { t } from "./i18n";

type Form = {
  source: string;
  server: string;
  port: string;
  sqlUser: string;
  reader: string;
  until: string;
  dryRun: boolean;
  sqlPassword: string;
  readerPassword: string;
};
type TextKey = "server" | "port" | "sqlUser" | "reader";

/** The seed's form: one source, its server, the two accounts, how far. */
const SeedForm: Component<{ view: StagedView; onSent: () => void }> = (props) => {
  const [form, setForm] = createStore<Form>({
    source: props.view.sources[0] ?? "",
    server: "",
    port: "",
    sqlUser: "",
    reader: "",
    until: "",
    dryRun: false,
    sqlPassword: "",
    readerPassword: "",
  });
  const step = useStep(() => props.onSent());
  const text = (key: TextKey, placeholder: string, label: string, hint?: string) => (
    <Field label={t(`settings:configuration.seed.${label}`)} hint={hint && t(hint)}>
      <input
        value={form[key]}
        placeholder={placeholder}
        autocomplete="off"
        required={key === "server"}
        inputmode={key === "port" ? "numeric" : undefined}
        onInput={(e) => setForm(key, e.currentTarget.value)}
      />
    </Field>
  );
  const send = () =>
    step.run(async () => {
      await configurationApi.seed({
        server: form.server.trim(),
        port: form.port ? Number(form.port) : null,
        sql_user: form.sqlUser || null,
        reader: form.reader || null,
        source: form.source || null,
        until: form.until ? Number(form.until.split("-")[0]) : null,
        dry_run: form.dryRun,
        sql_password: form.sqlPassword,
        reader_password: form.readerPassword,
      });
      setForm({ sqlPassword: "", readerPassword: "" });
      return t("settings:configuration.seed.sent");
    });
  const ready = () => !!form.server.trim() && !!form.sqlPassword && !!form.readerPassword;
  return (
    <form
      class="st-form"
      data-testid="config-seed"
      onSubmit={(e) => {
        e.preventDefault();
        void send();
      }}
    >
      <Field label={t("settings:configuration.seed.source")}>
        <select value={form.source} onChange={(e) => setForm("source", e.currentTarget.value)}>
          <For each={props.view.sources}>{(s) => <option value={s}>{s}</option>}</For>
        </select>
      </Field>
      {text("server", "sql.entidad.example", "server", "settings:configuration.seed.serverHint")}
      {text("port", "1433", "port")}
      {text("sqlUser", "sa", "sqlUser")}
      <Field label={t("settings:configuration.seed.sqlPassword")}>
        <SecretInput value={form.sqlPassword} required onInput={(v) => setForm("sqlPassword", v)} />
      </Field>
      {text("reader", "qd_reader", "reader")}
      <Field
        label={t("settings:configuration.seed.readerPassword")}
        hint={t("settings:configuration.seed.readerHint")}
      >
        <SecretInput
          value={form.readerPassword}
          required
          onInput={(v) => setForm("readerPassword", v)}
        />
      </Field>
      <Field label={t("settings:configuration.seed.until")}>
        <select value={form.until} onChange={(e) => setForm("until", e.currentTarget.value)}>
          <option value="">{t("settings:configuration.seed.allSteps")}</option>
          <For each={props.view.seed}>{(s) => <option value={s.step}>{s.step}</option>}</For>
        </select>
      </Field>
      <Toggle checked={form.dryRun} onChange={(v) => setForm("dryRun", v)}>
        {t("settings:configuration.seed.dryRun")}
      </Toggle>
      <p class="table__muted">{t("settings:configuration.seed.memory")}</p>
      <div class="st-actions st-actions--start">
        <button type="submit" class="fk-btn fk-btn--primary" disabled={step.busy() || !ready()}>
          {t("settings:configuration.seed.send")}
        </button>
      </div>
      <NoticeBox notice={step.notice()} />
    </form>
  );
};

/**
 * The release's seed sown into one source's SQL Server by the agent: the
 * passwords typed here go to the core's memory and to the agent once,
 * never stored.
 */
export const ConfigurationSeed: Component<{
  view: StagedView;
  mayLoad: boolean;
  onSent: () => void;
}> = (props) => (
  <div class="card">
    <h2 class="st-config__h">{t("settings:configuration.seed.title")}</h2>
    <Show
      when={props.view.seed.length > 0}
      fallback={<p class="table__muted">{t("settings:configuration.seed.none")}</p>}
    >
      <ol class="st-config__steps">
        <For each={props.view.seed}>
          {(s) => (
            <li>
              <span class="st-mono">{s.step}</span>{" "}
              <span class="table__muted">{s.description}</span>
            </li>
          )}
        </For>
      </ol>
      <p class="table__muted">{t("settings:configuration.seed.intro")}</p>
      <Show
        when={props.mayLoad}
        fallback={
          <p class="st-notice st-notice--warn">{t("settings:configuration.orders.needsAction")}</p>
        }
      >
        <SeedForm view={props.view} onSent={props.onSent} />
      </Show>
    </Show>
  </div>
);
