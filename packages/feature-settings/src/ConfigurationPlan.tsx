import { For, Show, type Component } from "solid-js";
import type { Plan } from "./configurationApi";
import { t } from "./i18n";

/** A stage's dry run: why it would be refused, and each item's two texts. */
export const ConfigurationPlan: Component<{ plan: Plan }> = (props) => (
  <div class="st-config__plan" data-testid="config-plan">
    <Show
      when={props.plan.refused}
      fallback={<p class="st-notice st-notice--warn">{t("settings:configuration.plan.ok")}</p>}
    >
      {(r) => (
        <div class="st-notice st-notice--error">
          <p>{t(`settings:configuration.errors.${r().error}`)}</p>
          <Show when={r().detail}>
            <p class="st-mono">{r().detail}</p>
          </Show>
          <ul>
            <For each={r().missing ?? []}>
              {(m) => (
                <li>
                  {t("settings:configuration.plan.needs", {
                    item: m.item,
                    needs: m.needs.join(", "),
                  })}
                </li>
              )}
            </For>
          </ul>
        </div>
      )}
    </Show>
    <For each={props.plan.changes}>
      {(c) => (
        <details>
          <summary class="st-mono">
            {c.item}{" "}
            <span class="table__muted">
              {c.before === null
                ? t("settings:configuration.plan.new")
                : c.before === c.after
                  ? t("settings:configuration.plan.same")
                  : t("settings:configuration.plan.changed")}
            </span>
          </summary>
          <div class="st-config__diff">
            <div>
              <h4>{t("settings:configuration.plan.installation")}</h4>
              <pre class="st-config__pre">{c.before ?? "—"}</pre>
            </div>
            <div>
              <h4>{t("settings:configuration.plan.release")}</h4>
              <pre class="st-config__pre">{c.after ?? "—"}</pre>
            </div>
          </div>
        </details>
      )}
    </For>
  </div>
);
