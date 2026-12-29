import { For, Show, type Component } from "solid-js";
import { formatDateTime } from "@knime-orchestador/i18n";
import { openStage, undoable } from "./configuration";
import { configurationApi, type Conflict, type Stage, type StagedView } from "./configurationApi";
import { useStep } from "./configurationStep";
import { NoticeBox } from "./common";
import { t } from "./i18n";

type Run = (step: () => Promise<string | undefined>) => Promise<void>;

/** The open stage: each conflict chosen, then finished or abandoned. */
const OpenStage: Component<{ version: string; stage: Stage; busy: boolean; run: Run }> = (
  props,
) => {
  const conflicts = () => props.stage.conflicts.filter((c) => !c.exported);
  const choose = (c: Conflict, choice: "local" | "release") =>
    props.run(async () => {
      await configurationApi.resolve(props.version, c, choice);
      const file = `${c.dataset}/${c.file}`;
      return choice === "local"
        ? t("settings:configuration.stages.keptLocal", { file })
        : t("settings:configuration.stages.keptRelease", { file });
    });
  return (
    <div class="st-config__open" data-testid="config-open-stage">
      <p class="st-notice st-notice--warn">
        {t("settings:configuration.stages.open", { n: props.stage.n, count: conflicts().length })}
      </p>
      <ul class="st-config__items">
        <For each={conflicts()}>
          {(c) => (
            <li>
              <span class="st-mono">
                {c.dataset}/{c.file}
              </span>
              <button
                type="button"
                class="fk-btn fk-btn--sm"
                disabled={props.busy}
                onClick={() => void choose(c, "local")}
              >
                {t("settings:configuration.stages.keepLocal")}
              </button>
              <button
                type="button"
                class="fk-btn fk-btn--sm"
                disabled={props.busy}
                onClick={() => void choose(c, "release")}
              >
                {t("settings:configuration.stages.keepRelease")}
              </button>
            </li>
          )}
        </For>
      </ul>
      <div class="st-actions st-actions--start">
        <button
          type="button"
          class="fk-btn fk-btn--primary"
          disabled={props.busy || conflicts().length > 0}
          onClick={() =>
            void props.run(async () => {
              const a = await configurationApi.finish(props.version);
              return t("settings:configuration.items.stageLoaded", { n: a.stage ?? 0 });
            })
          }
        >
          {t("settings:configuration.stages.finish")}
        </button>
        <button
          type="button"
          class="fk-btn"
          disabled={props.busy}
          onClick={() =>
            void props.run(async () => {
              const a = await configurationApi.abandon(props.version);
              return t("settings:configuration.stages.abandoned", { n: a.stage ?? 0 });
            })
          }
        >
          {t("settings:configuration.stages.abandon")}
        </button>
      </div>
    </div>
  );
};

/** Every stage recorded. */
const StagesTable: Component<{ stages: Stage[] }> = (props) => (
  <div class="st-table-wrap">
    <table class="table" data-testid="config-stages">
      <thead>
        <tr>
          <th>{t("settings:configuration.stages.n")}</th>
          <th>{t("settings:configuration.stages.items")}</th>
          <th>{t("settings:configuration.state")}</th>
          <th>{t("settings:configuration.stages.at")}</th>
        </tr>
      </thead>
      <tbody>
        <For each={props.stages}>
          {(s) => (
            <tr>
              <td>{s.n}</td>
              <td title={s.items.join("\n")}>{s.items.length}</td>
              <td>
                <span class={`badge ${stateTone(s.state)}`}>
                  {t(`settings:configuration.stages.state.${s.state}`)}
                </span>
              </td>
              <td>{formatDateTime(s.at)}</td>
            </tr>
          )}
        </For>
      </tbody>
    </table>
  </div>
);

/** The stage still open (its conflicts chosen here), every stage recorded, the last one undone. */
/** A stage's badge: loaded green, open with conflicts a warning, closed muted. */
const stateTone = (state: string) =>
  state === "conflicts" ? "st-badge--warn" : state === "loaded" ? "" : "badge--muted";

export const ConfigurationStages: Component<{
  version: string;
  view: StagedView;
  onChanged: () => void;
}> = (props) => {
  const step = useStep(() => props.onChanged());
  const last = () => undoable(props.view.stages);
  const undo = (n: number) =>
    step.run(async () => {
      const a = await configurationApi.undo(props.version);
      const kept = a.kept ?? [];
      return kept.length > 0
        ? t("settings:configuration.stages.undoneKept", { n, items: kept.join(", ") })
        : t("settings:configuration.stages.undone", { n });
    });
  return (
    <div class="card">
      <h2 class="st-config__h">{t("settings:configuration.stages.title")}</h2>
      <Show when={openStage(props.view.stages)}>
        {(s) => <OpenStage version={props.version} stage={s()} busy={step.busy()} run={step.run} />}
      </Show>
      <Show
        when={props.view.stages.length > 0}
        fallback={<p class="table__muted">{t("settings:configuration.stages.none")}</p>}
      >
        <StagesTable stages={props.view.stages} />
      </Show>
      <Show when={last()}>
        {(s) => (
          <div class="st-config__undo">
            <p class="table__muted">{t("settings:configuration.stages.undoWhat")}</p>
            <button
              type="button"
              class="fk-btn"
              disabled={step.busy()}
              onClick={() => void undo(s().n)}
            >
              {t("settings:configuration.stages.undo", { n: s().n })}
            </button>
          </div>
        )}
      </Show>
      <NoticeBox notice={step.notice()} />
    </div>
  );
};
