/* eslint-disable max-lines-per-function -- TODO(0034): split */
import "./settings.css";
import { createMemo, createResource, createSignal, For, Show, type Component } from "solid-js";
import { buildDraftKey, useDraft } from "@knime-orchestador/feature-kit";
import { DraftOffer } from "@knime-orchestador/feature-kit/ui";
import { settingsApi, type PlatformSettings, type Section, type Source } from "./api";
import { Field, NoticeBox, SectionHeader, SourceNote, useAction } from "./common";
import { t } from "./i18n";
import { browserZones, zoneList } from "./timezones";

/** The IANA names the browser knows; empty on an old browser, which gets a text field. */
const ZONES = browserZones();

/** Settings → Platform: the installation's time zone (decision 0079) and how
 * long a session lasts. */
export const PlatformPage: Component = () => {
  const [timezone, setTimezone] = createSignal("UTC");
  const [idleHours, setIdleHours] = createSignal("");
  const [maxHours, setMaxHours] = createSignal("");
  const [source, setSource] = createSignal<Source>();
  const save = useAction();
  // From the loaded value, not every pick: rebuilding the options would reset the selection.
  const [saved, setSaved] = createSignal("UTC");
  const options = createMemo(() => zoneList(ZONES, saved()));

  const [ready, setReady] = createSignal(false);
  const load = (s: Section<PlatformSettings>) => {
    setTimezone(s.value.timezone);
    setSaved(s.value.timezone);
    setIdleHours(hoursText((s.value.session_idle_minutes ?? 0) / 60));
    setMaxHours(hoursText(s.value.session_max_hours ?? 0));
    setSource(s.source);
    setReady(true);
  };

  // What was typed and not saved survives the session's end.
  const draft = useDraft(
    buildDraftKey("/settings/platform", "platform"),
    () => ({ timezone: timezone(), idle: idleHours(), max: maxHours() }),
    {
      ready,
      restore: (v) => {
        if (typeof v.timezone === "string") setTimezone(v.timezone);
        if (typeof v.idle === "string") setIdleHours(v.idle);
        if (typeof v.max === "string") setMaxHours(v.max);
      },
    },
  );

  const [settings] = createResource(async () => {
    const all = await settingsApi.all();
    load(all.platform);
    return all;
  });

  return (
    <section class="feature">
      <SectionHeader title={t("settings:platform.title")} subtitle={t("settings:platform.intro")} />
      <Show when={settings.error}>
        <p class="st-notice st-notice--error">{t("settings:platform.readError")}</p>
      </Show>
      <Show when={source()}>
        {(src) => (
          <SourceNote
            source={src()}
            onReset={() =>
              save.run(async () => {
                const all = await settingsApi.reset("platform");
                load(all.platform);
                await draft.done();
                return t("settings:platform.reset");
              })
            }
          />
        )}
      </Show>

      <DraftOffer draft={draft} />
      <form
        ref={draft.attach}
        class="card st-form"
        onSubmit={(e) => {
          e.preventDefault();
          void save.run(async () => {
            load(await settingsApi.savePlatform(platformOf(timezone(), idleHours(), maxHours())));
            await draft.done();
            return t("settings:platform.saved");
          });
        }}
      >
        <Field
          label={t("settings:platform.timezone")}
          error={save.fields()["timezone"]}
          tip={t("settings:platform.timezoneHelp")}
          hint={t("settings:platform.timezoneHint")}
        >
          <Show
            when={ZONES.length > 0}
            fallback={
              <input
                value={timezone()}
                placeholder="America/Bogota"
                onInput={(e) => setTimezone(e.currentTarget.value)}
              />
            }
          >
            <select value={timezone()} onChange={(e) => setTimezone(e.currentTarget.value)}>
              <For each={options().top}>
                {(zone) => (
                  <option value={zone} selected={zone === timezone()}>
                    {zone}
                  </option>
                )}
              </For>
              <For each={options().groups}>
                {(g) => (
                  <optgroup label={g.region}>
                    <For each={g.zones}>
                      {(zone) => (
                        <option value={zone} selected={zone === timezone()}>
                          {zone}
                        </option>
                      )}
                    </For>
                  </optgroup>
                )}
              </For>
            </select>
          </Show>
        </Field>
        <SessionFields
          idle={idleHours()}
          max={maxHours()}
          onIdle={setIdleHours}
          onMax={setMaxHours}
          errors={save.fields()}
        />
        <div class="st-actions">
          <button type="submit" class="fk-btn st-primary" disabled={save.busy()}>
            {save.busy() ? t("settings:platform.saving") : t("settings:platform.save")}
          </button>
        </div>
        <NoticeBox notice={save.notice()} />
      </form>
    </section>
  );
};

/** Hours as the field shows them; empty for 0 (the server's own). */
const hoursText = (hours: number) => (hours ? String(Math.round(hours * 100) / 100) : "");

/** What is saved: the session fields' hours as minutes and hours (0 when empty). */
const platformOf = (timezone: string, idleHours: string, maxHours: string): PlatformSettings => ({
  timezone,
  session_idle_minutes: Math.round(Number(idleHours || 0) * 60),
  session_max_hours: Math.round(Number(maxHours || 0)),
});

/** How long a session lasts, in hours: unused, and at most. Empty: the server's. */
const SessionFields: Component<{
  idle: string;
  max: string;
  onIdle: (v: string) => void;
  onMax: (v: string) => void;
  errors: Record<string, string | undefined>;
}> = (props) => (
  <div class="st-row">
    <Field
      label={t("settings:platform.sessionIdle")}
      error={props.errors["session_idle_minutes"]}
      tip={t("settings:platform.sessionIdleHelp")}
      hint={t("settings:platform.sessionDefaultHint", { hours: 8 })}
    >
      <input
        type="number"
        min="0.1"
        max="24"
        step="0.25"
        placeholder="8"
        value={props.idle}
        onInput={(e) => props.onIdle(e.currentTarget.value)}
      />
    </Field>
    <Field
      label={t("settings:platform.sessionMax")}
      error={props.errors["session_max_hours"]}
      tip={t("settings:platform.sessionMaxHelp")}
      hint={t("settings:platform.sessionDefaultHint", { hours: 12 })}
    >
      <input
        type="number"
        min="1"
        max="72"
        step="1"
        placeholder="12"
        value={props.max}
        onInput={(e) => props.onMax(e.currentTarget.value)}
      />
    </Field>
  </div>
);
