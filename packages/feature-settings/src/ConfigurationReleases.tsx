import { For, Show, type Component } from "solid-js";
import { refusalText, type Release } from "./configurationApi";
import { t } from "./i18n";

/**
 * The releases a page opens: those received to be staged (`staged`, or
 * `applied` once every item is loaded); a release loaded whole with `qd
 * config apply` is not.
 */
export const stageable = (r: Release) =>
  r.staged === true && (r.state === "staged" || r.state === "applied");

/** Every release the installation received, the one open marked. */
export const ConfigurationReleases: Component<{
  releases: Release[];
  error?: unknown;
  open?: string;
  onOpen: (version: string) => void;
}> = (props) => (
  <div class="card">
    <h2 class="st-config__h">{t("settings:configuration.releases")}</h2>
    <Show when={props.error}>
      <p class="st-notice st-notice--error">{refusalText(props.error)}</p>
    </Show>
    <Show
      when={props.releases.length > 0}
      fallback={<p class="table__muted">{t("settings:configuration.noReleases")}</p>}
    >
      <div class="st-table-wrap">
        <table class="table">
          <thead>
            <tr>
              <th>{t("settings:configuration.version")}</th>
              <th>{t("settings:configuration.state")}</th>
              <th>{t("settings:configuration.datasets")}</th>
              <th />
            </tr>
          </thead>
          <tbody>
            <For each={props.releases}>
              {(r) => (
                <tr classList={{ "st-config__selected": r.version === props.open }}>
                  <td class="st-mono">{r.version}</td>
                  <td>
                    <span class="badge">{t(`settings:configuration.releaseState.${r.state}`)}</span>
                  </td>
                  <td>{r.datasets.length}</td>
                  <td>
                    <Show when={stageable(r) && r.version !== props.open}>
                      <button
                        type="button"
                        class="fk-btn fk-btn--sm"
                        onClick={() => props.onOpen(r.version)}
                      >
                        {t("settings:configuration.open")}
                      </button>
                    </Show>
                  </td>
                </tr>
              )}
            </For>
          </tbody>
        </table>
      </div>
    </Show>
  </div>
);
