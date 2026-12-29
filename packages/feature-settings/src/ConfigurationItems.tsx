import { createSignal, For, Show, type Component } from "solid-js";
import {
  counts,
  grouped,
  openStage,
  suggested,
  toggleGroup,
  type Entry,
  type Group,
} from "./configuration";
import { configurationApi, type Plan, type StagedView } from "./configurationApi";
import { ConfigurationPlan } from "./ConfigurationPlan";
import { useStep } from "./configurationStep";
import { NoticeBox } from "./common";
import { t } from "./i18n";

/** A group with more items than this opens folded. */
const FOLD = 15;

/** An item's state on the installation, in words. */
function markText(e: Entry): string {
  if (e.mark?.state === "loaded")
    return t("settings:configuration.items.loaded", { n: e.mark.stage ?? 0 });
  if (e.mark?.state === "set_aside") return t("settings:configuration.items.setAside");
  return t(`settings:configuration.change.${e.item.change}`);
}

/** One group: its own checkbox (every pending item) and one per item. */
const ItemGroup: Component<{
  group: Group;
  chosen: Set<string>;
  locked: boolean;
  onChoose: (next: Set<string>) => void;
  onPending: (id: string) => void;
}> = (props) => {
  const pending = () => props.group.entries.filter((e) => e.pending);
  const pick = (id: string, on: boolean) => {
    const next = new Set(props.chosen);
    if (on) next.add(id);
    else next.delete(id);
    props.onChoose(next);
  };
  return (
    <fieldset class="st-config__group">
      <legend>
        <label class="st-check">
          <input
            type="checkbox"
            disabled={props.locked || pending().length === 0}
            checked={pending().length > 0 && pending().every((e) => props.chosen.has(e.item.id))}
            onChange={() => props.onChoose(toggleGroup(props.chosen, props.group.entries))}
          />
          {t(`settings:configuration.group.${props.group.group}`)} ({props.group.entries.length})
        </label>
      </legend>
      <details class="st-config__fold" open={props.group.entries.length <= FOLD}>
        <summary>
          {t("settings:configuration.items.show", { count: props.group.entries.length })}
        </summary>
        <ul class="st-config__items">
          <For each={props.group.entries}>
            {(e) => (
              <li classList={{ "st-config__done": !e.pending }}>
                <label class="st-check">
                  <input
                    type="checkbox"
                    data-item={e.item.id}
                    disabled={!e.pending || props.locked}
                    checked={props.chosen.has(e.item.id)}
                    onChange={(ev) => pick(e.item.id, ev.currentTarget.checked)}
                  />
                  <span class="st-mono">{e.item.name}</span>
                </label>
                <span class="badge st-badge--muted">{markText(e)}</span>
                <Show when={e.mark?.state === "set_aside"}>
                  <button type="button" class="st-link" onClick={() => props.onPending(e.item.id)}>
                    {t("settings:configuration.items.backToPending")}
                  </button>
                </Show>
              </li>
            )}
          </For>
        </ul>
      </details>
    </fieldset>
  );
};

/** The release's items by group: chosen, previewed, loaded as a stage or set aside. */
export const ConfigurationItems: Component<{
  version: string;
  view: StagedView;
  onChanged: () => void;
}> = (props) => {
  const [chosen, setChosen] = createSignal(new Set<string>());
  const [plan, setPlan] = createSignal<Plan>();
  const step = useStep();
  const open = () => openStage(props.view.stages);
  const proposed = () => suggested(props.view, chosen());
  const choose = (next: Set<string>) => {
    setChosen(next);
    setPlan(undefined);
  };
  const ids = () => [...chosen()];
  const done = (text: string) => {
    choose(new Set<string>());
    props.onChanged();
    return text;
  };
  const preview = () =>
    step.run(async () => {
      setPlan(await configurationApi.plan(props.version, ids()));
      return undefined;
    });
  const load = () =>
    step.run(async () => {
      const a = await configurationApi.load(props.version, ids());
      const n = a.stage ?? 0;
      const text = t("settings:configuration.items.stageLoaded", { n });
      // With conflicts the open stage's card says so, and goes when it closes.
      done(text);
      return a.state === "conflicts" ? undefined : text;
    });
  const aside = (list: string[], on: boolean) =>
    step.run(async () => {
      await configurationApi.setAside(props.version, list, on);
      return done(t(`settings:configuration.items.${on ? "asideDone" : "pendingAgain"}`));
    });
  const none = () => step.busy() || chosen().size === 0;

  return (
    <div class="card">
      <h2 class="st-config__h">
        {t("settings:configuration.items.title", { version: props.version })}
      </h2>
      <p class="table__muted" data-testid="config-counts">
        {t("settings:configuration.items.counts", counts(props.view))}
      </p>
      <For each={grouped(props.view)}>
        {(g) => (
          <ItemGroup
            group={g}
            chosen={chosen()}
            locked={!!open()}
            onChoose={choose}
            onPending={(id) => void aside([id], false)}
          />
        )}
      </For>
      <Show when={proposed().length > 0}>
        <p class="st-notice st-notice--warn">
          {t("settings:configuration.items.proposed", { items: proposed().join(", ") })}{" "}
          <button
            type="button"
            class="st-link"
            onClick={() => choose(new Set([...chosen(), ...proposed()]))}
          >
            {t("settings:configuration.items.addProposed")}
          </button>
        </p>
      </Show>
      <Show when={open()}>
        <p class="st-notice st-notice--warn">{t("settings:configuration.items.openFirst")}</p>
      </Show>
      <div class="st-actions st-actions--start">
        <button type="button" class="fk-btn" disabled={none()} onClick={() => void preview()}>
          {t("settings:configuration.items.preview")}
        </button>
        <button
          type="button"
          class="fk-btn fk-btn--primary"
          disabled={none() || !!open()}
          onClick={() => void load()}
        >
          {t("settings:configuration.items.load", { count: chosen().size })}
        </button>
        <button
          type="button"
          class="fk-btn"
          disabled={none()}
          onClick={() => void aside(ids(), true)}
        >
          {t("settings:configuration.items.setAsideAction")}
        </button>
      </div>
      <NoticeBox notice={step.notice()} />
      <Show when={plan()}>{(p) => <ConfigurationPlan plan={p()} />}</Show>
    </div>
  );
};
