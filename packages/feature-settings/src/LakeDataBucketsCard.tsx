import { createResource, createSignal, For, Show, type Component } from "solid-js";
import { SettingsApiError } from "./api";
import { Field, NoticeBox, useAction } from "./common";
import { t } from "./i18n";
import {
  bucketRows,
  bucketTone,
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
            <ul class="st-buckets">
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
        <NewBucketField
          name={name()}
          onName={setName}
          busy={row.busy()}
          onCreate={() => void mark(name(), true)}
        />
      </Show>
      <NoticeBox notice={row.notice()} />
      <div class="st-actions">
        <button type="button" class="fk-btn" disabled={state.loading} onClick={() => refetch()}>
          {state.loading ? t("settings:lake.replica.checking") : t("settings:lake.replica.check")}
        </button>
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
    <li class="st-bucket">
      <div class="st-bucket__head">
        <span class="st-mono st-bucket__name">{b().bucket}</span>
        <span class={`badge st-badge--${bucketTone(b())}`}>{kind()}</span>
        <Show when={b().layers}>
          <span class="badge st-badge--accent">{t("settings:lake.data.layers")}</span>
        </Show>
        <Show when={!b().in_lake && !b().pending}>
          <span class="badge st-badge--danger">{t("settings:lake.data.missing")}</span>
        </Show>
      </div>
      <div class="st-bucket__facts">
        <Show when={b().data}>
          <Show when={!b().layers}>
            <div>{t("settings:lake.data.offered")}</div>
          </Show>
          <div>{lifecycleLine(b())}</div>
          <div>
            {t("settings:lake.data.editInConsole")}{" "}
            <a class="link" href={LAKE_CONSOLE} target="_top">
              {t("settings:lake.data.openConsole")}
            </a>
          </div>
          <div>{readersLine(b())}</div>
        </Show>
        <Show when={layersLine(b())}>{(line) => <div>{line()}</div>}</Show>
        <Show when={catalogsLine(b())}>
          {(line) => <div class="st-bucket__catalogs">{line()}</div>}
        </Show>
        <Show when={b().pending}>
          <div>{pendingLine(b())}</div>
        </Show>
      </div>
      <BucketActions {...props} />
    </li>
  );
};

/** What the person may do to a bucket: mark (or create) it, mark it for
 *  layers, unmark it; nothing when none applies. */
const BucketActions: Component<{
  bucket: DataBucket;
  manages: boolean;
  busy: boolean;
  onMark: (create: boolean) => void;
  onUnmark: () => void;
  onLayers: () => void;
}> = (props) => {
  const b = () => props.bucket;
  const mark = () => props.manages && !b().internal && !b().data && (b().in_lake || b().pending);
  const layers = () =>
    props.manages && b().data && !b().layers && mayHoldLayers(b().bucket) && b().in_lake;
  const unmark = () => props.manages && b().data && b().readers.length === 0;
  return (
    <Show when={mark() || layers() || unmark()}>
      <div class="st-bucket__actions">
        <Show when={mark()}>
          <button
            type="button"
            class={b().pending ? "fk-btn fk-btn--sm st-primary" : "fk-btn fk-btn--sm"}
            disabled={props.busy}
            onClick={() => props.onMark(!b().in_lake)}
          >
            {b().in_lake ? t("settings:lake.data.mark") : t("settings:lake.data.create")}
          </button>
        </Show>
        <Show when={layers()}>
          <button
            type="button"
            class="fk-btn fk-btn--sm"
            disabled={props.busy}
            onClick={() => props.onLayers()}
          >
            {t("settings:lake.data.markLayers")}
          </button>
        </Show>
        <Show when={unmark()}>
          <button
            type="button"
            class="fk-btn fk-btn--sm fk-btn--danger"
            disabled={props.busy}
            onClick={() => props.onUnmark()}
          >
            {t("settings:lake.data.unmark")}
          </button>
        </Show>
      </div>
    </Show>
  );
};

/** A new data bucket's name and the button that creates and marks it. */
const NewBucketField: Component<{
  name: string;
  onName: (name: string) => void;
  busy: boolean;
  onCreate: () => void;
}> = (props) => (
  <div class="st-lake__new">
    <h3 class="st-subtitle">{t("settings:lake.data.newTitle")}</h3>
    <div class="st-lake__new-row">
      <Field
        label={t("settings:lake.data.newName")}
        error={
          props.name && !validDataBucket(props.name) ? t("settings:lake.data.newHint") : undefined
        }
        hint={t("settings:lake.data.newHint")}
      >
        <input
          class="st-input"
          autocomplete="off"
          value={props.name}
          onInput={(e) => props.onName(e.currentTarget.value.trim())}
        />
      </Field>
      <button
        type="button"
        class="fk-btn st-primary"
        disabled={props.busy || !validDataBucket(props.name)}
        onClick={() => props.onCreate()}
      >
        {t("settings:lake.data.create")}
      </button>
    </div>
  </div>
);
