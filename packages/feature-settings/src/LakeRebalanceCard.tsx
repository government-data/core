import { createResource, For, onCleanup, Show, type Component } from "solid-js";
import { SettingsApiError } from "./api";
import { NoticeBox, useAction } from "./common";
import { t } from "./i18n";
import { rebalanceLine, rebalancePoolRows } from "./lakeMove";
import type { MachinesApi } from "./machinesApi";

/** How often the card asks again while a rebalance runs. */
const EVERY_MS = 10_000;

/**
 * Settings → Lake, the rebalance (core decision 0110): how far apart the
 * pools' used shares are; a start once they differ by more than the
 * threshold and no pool decommissions; every pool of the lake with its
 * machines and space (one pool too, and before any rebalance), with its
 * status and what moved once one started; a stop. Read again every 10 s
 * while it runs.
 */
export const LakeRebalanceCard: Component<{ api: MachinesApi; manages: boolean }> = (props) => {
  const [state, { refetch }] = createResource(() => props.api.lakeRebalance());
  const row = useAction();

  const timer = setInterval(() => {
    if (state.latest?.running) void refetch();
  }, EVERY_MS);
  onCleanup(() => clearInterval(timer));

  const act = (action: "start" | "stop") =>
    row.run(async () => {
      await props.api.rebalanceAct(action);
      await refetch();
      return t(`settings:lake.rebalance.done.${action}`);
    });

  return (
    <div class="card">
      <h2 class="st-subtitle">{t("settings:lake.rebalance.title")}</h2>
      <p>{t("settings:lake.rebalance.intro")}</p>
      <Show when={state.error}>
        <p class="st-notice st-notice--error">
          {state.error instanceof SettingsApiError
            ? state.error.message
            : t("settings:lake.rebalance.loadError")}
        </p>
      </Show>
      <Show when={state.latest}>
        {(r) => (
          <>
            <p class={r().refusal ? "table__muted" : "st-notice"}>{rebalanceLine(r())}</p>
            <Show when={r().pools.length > 0}>
              <h3 class="st-subtitle">{t("settings:lake.rebalance.pools")}</h3>
              <ul class="st-buckets">
                <For each={rebalancePoolRows(r())}>
                  {(p) => (
                    <li class="st-bucket">
                      <div class="st-bucket__head">
                        <span class="st-mono st-bucket__name">{p.title}</span>
                        <span class="badge st-badge--muted">{p.usage}</span>
                      </div>
                      <div class="st-bucket__facts">
                        <div>{p.machines}</div>
                        <Show when={p.moved}>
                          <div>{p.moved}</div>
                        </Show>
                      </div>
                    </li>
                  )}
                </For>
              </ul>
            </Show>
          </>
        )}
      </Show>
      <NoticeBox notice={row.notice()} />
      <div class="st-actions">
        <button type="button" class="fk-btn" disabled={state.loading} onClick={() => refetch()}>
          {state.loading ? t("settings:lake.replica.checking") : t("settings:lake.replica.check")}
        </button>
        <Show when={props.manages && state.latest && !state.latest.running}>
          <button
            type="button"
            class="fk-btn st-primary"
            disabled={row.busy() || !!state.latest?.refusal}
            onClick={() => void act("start")}
          >
            {t("settings:lake.rebalance.start")}
          </button>
        </Show>
        <Show when={props.manages && state.latest?.running}>
          <button
            type="button"
            class="fk-btn fk-btn--danger"
            disabled={row.busy()}
            onClick={() => void act("stop")}
          >
            {t("settings:lake.rebalance.stop")}
          </button>
        </Show>
      </div>
    </div>
  );
};
