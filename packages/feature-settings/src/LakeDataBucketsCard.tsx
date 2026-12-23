import { createResource, createSignal, For, Show, type Component } from "solid-js";
import { SettingsApiError } from "./api";
import { Field, NoticeBox, useAction } from "./common";
import { t } from "./i18n";
import {
  bucketRows,
  LAKE_CONSOLE,
  catalogsLine,
  layersLine,
  lifecycleLine,
  mayHoldLayers,
  pendingLine,
  readersLine,
  validDataBucket,
} from "./lakeData";
import type { DataBucket, MachinesApi } from "./machinesApi";

/**
 * Settings → Lake, the data buckets (quality decision 0114, amendment of
 * 2026-12-22): every bucket of the lake; a data bucket shows its rotation
 * (its lifecycle, read only: the lake console edits it) and who reads it; a
 * bucket that is not internal may be marked, a new one created and marked,
 * a data bucket no source reads unmarked. A data bucket may also be marked
 * for layers (quality decision 0114, layers per bucket): datasets' tables
 * live in it with its own query-engine key; refused while its lifecycle
 * expires or moves current objects, never unmarked while it holds tables.
 * Every change is audited by the API.
 */
export const LakeDataBucketsCard: Component<{ api: MachinesApi; manages: boolean }> = (props) => {
  const [state, { refetch }] = createResource(() => props.api.dataBuckets());
  const row = useAction();
  const [name, setName] = createSignal("");

  const mark = (bucket: string, create: boolean) =>
    row.run(async () => {
      await props.api.markDataBucket(bucket, create);
      await refetch();
      setName("");
      return t(`settings:lake.data.done.${create ? "created" : "marked"}`, { bucket });
    });
  const layers = (bucket: string) => {
    if (!globalThis.confirm?.(t("settings:lake.data.confirmLayers", { bucket }))) return;
    void row.run(async () => {
      await props.api.markLayers(bucket);
      await refetch();
      return t("settings:lake.data.done.layers", { bucket });
    });
  };
  const unmark = (bucket: string) => {
    if (!globalThis.confirm?.(t("settings:lake.data.confirmUnmark", { bucket }))) return;
    void row.run(async () => {
      await props.api.unmarkDataBucket(bucket);
      await refetch();
      return t("settings:lake.data.done.unmarked", { bucket });
    });
  };

  return (
    <div class="card" data-card="data-buckets">
      <h2 class="st-subtitle">{t("settings:lake.data.title")}</h2>
      <p>{t("settings:lake.data.intro")}</p>
      <Show when={state.error}>
        <p class="st-notice st-notice--error">
          {state.error instanceof SettingsApiError
            ? state.error.message
            : t("settings:lake.data.loadError")}
        </p>
      </Show>
      <Show when={state.latest?.lake_error}>
        {(why) => (
          <p class="st-notice st-notice--error">
            {t("settings:lake.data.lakeError", { detail: why() })}
          </p>
        )}
      </Show>
      <Show when={state.latest}>
        {(v) => (
          <Show
            when={v().buckets.some((b) => !b.internal)}
            fallback={<p class="table__muted">{t("settings:lake.data.none")}</p>}
          >
            <ul>
              <For each={bucketRows(v().buckets)}>
                {(b) => (
                  <BucketRow
                    bucket={b}
                    manages={props.manages}
                    busy={row.busy()}
                    onMark={(create) => void mark(b.bucket, create)}
                    onUnmark={() => unmark(b.bucket)}
                    onLayers={() => layers(b.bucket)}
                  />
                )}
              </For>
            </ul>
          </Show>
        )}
      </Show>
      <Show when={props.manages}>
        <NewBucketField name={name()} onName={setName} />
      </Show>
      <NoticeBox notice={row.notice()} />
      <div class="st-actions">
        <button type="button" class="fk-btn" disabled={state.loading} onClick={() => refetch()}>
          {state.loading ? t("settings:lake.replica.checking") : t("settings:lake.replica.check")}
        </button>
        <Show when={props.manages}>
          <button
            type="button"
            class="fk-btn st-primary"
            disabled={row.busy() || !validDataBucket(name())}
            onClick={() => void mark(name(), true)}
          >
            {t("settings:lake.data.create")}
          </button>
        </Show>
      </div>
    </div>
  );
};

const BucketRow: Component<{
  bucket: DataBucket;
  manages: boolean;
  busy: boolean;
  onMark: (create: boolean) => void;
  onUnmark: () => void;
  onLayers: () => void;
}> = (props) => {
  const b = () => props.bucket;
  const kind = () =>
    b().internal
      ? t("settings:lake.data.internal")
      : b().data
        ? t("settings:lake.data.data")
        : b().pending
          ? t("settings:lake.data.pending")
          : t("settings:lake.data.notData");
  return (
    <li>
      <strong class="mono">{b().bucket}</strong> · {kind()}
      <Show when={b().layers}> · {t("settings:lake.data.layers")}</Show>
      <Show when={!b().in_lake && !b().pending}>
        {" "}
        · <span class="st-field__error">{t("settings:lake.data.missing")}</span>
      </Show>
      <Show when={b().data}>
        <Show when={!b().layers}>
          <div class="table__muted">{t("settings:lake.data.offered")}</div>
        </Show>
        <div class="table__muted">{lifecycleLine(b())}</div>
        <div class="table__muted">
          {t("settings:lake.data.editInConsole")}{" "}
          <a href={LAKE_CONSOLE} target="_top">
            {t("settings:lake.data.openConsole")}
          </a>
        </div>
        <div class="table__muted">{readersLine(b())}</div>
      </Show>
      <Show when={layersLine(b())}>{(line) => <div class="table__muted">{line()}</div>}</Show>
      <Show when={catalogsLine(b())}>
        {(line) => <div class="table__muted mono">{line()}</div>}
      </Show>
      <Show when={b().pending}>
        <div class="table__muted">{pendingLine(b())}</div>
      </Show>
      <Show when={props.manages && !b().internal && !b().data && (b().in_lake || b().pending)}>
        <button
          type="button"
          class={b().pending ? "fk-btn st-primary" : "fk-btn"}
          disabled={props.busy}
          onClick={() => props.onMark(!b().in_lake)}
        >
          {b().in_lake ? t("settings:lake.data.mark") : t("settings:lake.data.create")}
        </button>
      </Show>
      <Show
        when={props.manages && b().data && !b().layers && mayHoldLayers(b().bucket) && b().in_lake}
      >
        <button type="button" class="fk-btn" disabled={props.busy} onClick={() => props.onLayers()}>
          {t("settings:lake.data.markLayers")}
        </button>
      </Show>
      <Show when={props.manages && b().data && b().readers.length === 0}>
        <button
          type="button"
          class="fk-btn fk-btn--danger"
          disabled={props.busy}
          onClick={() => props.onUnmark()}
        >
          {t("settings:lake.data.unmark")}
        </button>
      </Show>
    </li>
  );
};

const NewBucketField: Component<{ name: string; onName: (name: string) => void }> = (props) => (
  <>
    <h3 class="st-subtitle">{t("settings:lake.data.newTitle")}</h3>
    <Field
      label={t("settings:lake.data.newName")}
      error={
        props.name && !validDataBucket(props.name) ? t("settings:lake.data.newHint") : undefined
      }
      hint={t("settings:lake.data.newHint")}
    >
      <input
        class="mono"
        autocomplete="off"
        value={props.name}
        onInput={(e) => props.onName(e.currentTarget.value.trim())}
      />
    </Field>
  </>
);
