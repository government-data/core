import { createResource, createSignal, For, Show, type Component } from "solid-js";
import { advisorApi, type AdvisorLink as Link } from "./api";
import { Field, NoticeBox, useAction } from "./common";
import { t } from "./i18n";

/**
 * A person's advisor link (decision 0098): the code matched by e-mail or
 * set by an administrator, which an administrator may override or give
 * back to the e-mail; and the offices an office supervisor reads. Hidden
 * when the quality module does not answer.
 */
export const AdvisorLink: Component<{ id: string }> = (props) => {
  const [link, setLink] = createSignal<Link>();
  const [code, setCode] = createSignal("");
  const [chosen, setChosen] = createSignal<string[]>([]);
  const action = useAction();
  const shown = (l: Link) => {
    setLink(l);
    setCode(l.advisor ?? "");
    setChosen(l.offices);
  };
  const [loaded] = createResource(
    () => props.id,
    async (id) => {
      try {
        shown(await advisorApi.link(id));
        return (await advisorApi.offices()).offices;
      } catch {
        setLink(undefined);
        return [];
      }
    },
  );
  const offices = () => [...new Set([...(loaded() ?? []), ...(link()?.offices ?? [])])].sort();
  const toggle = (office: string, on: boolean) =>
    setChosen((c) => (on ? [...c, office] : c.filter((o) => o !== office)));
  const run = (call: () => Promise<Link>) =>
    void action.run(async () => {
      shown(await call());
      return t("settings:users.advisor.saved");
    });

  return (
    <Show when={link()}>
      {(l) => (
        <fieldset class="st-capabilities">
          <legend>{t("settings:users.advisor.title")}</legend>
          <p class="st-notice">{t(`settings:users.advisor.source.${l().source}`)}</p>
          <div class="st-row">
            <Field
              label={t("settings:users.advisor.code")}
              hint={t("settings:users.advisor.codeHint")}
            >
              <input value={code()} onInput={(e) => setCode(e.currentTarget.value)} />
            </Field>
          </div>
          <div class="st-actions">
            <button
              type="button"
              class="fk-btn"
              disabled={action.busy()}
              onClick={() => run(() => advisorApi.override(props.id, code().trim() || null))}
            >
              {t("settings:users.advisor.override")}
            </button>
            <Show when={l().source === "admin"}>
              <button
                type="button"
                class="fk-btn"
                disabled={action.busy()}
                onClick={() => run(() => advisorApi.byEmail(props.id))}
              >
                {t("settings:users.advisor.byEmail")}
              </button>
            </Show>
          </div>
          <Show when={offices().length > 0}>
            <p class="st-field__label">{t("settings:users.advisor.offices")}</p>
            <For each={offices()}>
              {(office) => (
                <label class="st-check">
                  <input
                    type="checkbox"
                    checked={chosen().includes(office)}
                    onChange={(e) => toggle(office, e.currentTarget.checked)}
                  />
                  {office}
                </label>
              )}
            </For>
            <div class="st-actions">
              <button
                type="button"
                class="fk-btn"
                disabled={action.busy()}
                onClick={() => run(() => advisorApi.setOffices(props.id, chosen()))}
              >
                {t("settings:users.advisor.saveOffices")}
              </button>
            </div>
          </Show>
          <NoticeBox notice={action.notice()} />
        </fieldset>
      )}
    </Show>
  );
};
