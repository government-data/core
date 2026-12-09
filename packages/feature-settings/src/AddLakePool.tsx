import { createSignal, For, Show, type Component } from "solid-js";
import { Modal } from "@knime-orchestador/feature-kit/ui";
import { formatDateTime } from "@knime-orchestador/i18n";
import { CopyButton, Field, NoticeBox, useAction } from "./common";
import { t } from "./i18n";
import { nodeNames, requestPoolJoin, type PoolJoins } from "./lakePools";
import type { MachinesApi } from "./machinesApi";

/** The pool's name and its nodes' names. */
const PoolForm: Component<{
  api: MachinesApi;
  action: ReturnType<typeof useAction>;
  onIssued: (joins: PoolJoins) => void;
  onCancel: () => void;
}> = (props) => {
  const [name, setName] = createSignal("");
  const [nodes, setNodes] = createSignal("");

  const submit = (e: Event) => {
    e.preventDefault();
    void props.action.run(async () => {
      props.onIssued(await requestPoolJoin(props.api, name().trim(), nodeNames(nodes()), true));
    });
  };

  return (
    <form class="st-form" onSubmit={submit}>
      <p>{t("settings:lake.pools.add.intro")}</p>
      <div class="st-row">
        <Field
          label={t("settings:lake.pools.add.name")}
          error={props.action.fields().pool}
          hint={t("settings:lake.pools.add.nameHint")}
        >
          <input
            value={name()}
            spellcheck={false}
            autocomplete="off"
            placeholder="pool-2"
            onInput={(e) => setName(e.currentTarget.value)}
          />
        </Field>
      </div>
      <div class="st-row">
        <Field
          label={t("settings:lake.pools.add.nodes")}
          error={props.action.fields().nodes ?? props.action.fields().node}
          hint={t("settings:lake.pools.add.nodesHint")}
        >
          <input
            value={nodes()}
            spellcheck={false}
            autocomplete="off"
            placeholder="lake-2, lake-3"
            onInput={(e) => setNodes(e.currentTarget.value)}
          />
        </Field>
      </div>
      <NoticeBox notice={props.action.notice()} />
      <div class="st-actions">
        <button
          type="button"
          class="fk-btn"
          disabled={props.action.busy()}
          onClick={() => props.onCancel()}
        >
          {t("settings:machines.join.cancel")}
        </button>
        <button
          type="submit"
          class="fk-btn st-primary"
          disabled={props.action.busy() || name().trim() === "" || nodeNames(nodes()).length === 0}
        >
          {props.action.busy()
            ? t("settings:machines.join.issuing")
            : t("settings:lake.pools.add.submit")}
        </button>
      </div>
    </form>
  );
};

/** Each node's command, once, and why the rest were not issued if one was refused. */
export const PoolJoinsShown: Component<{ joins: PoolJoins; onDone: () => void }> = (props) => (
  <div class="st-form">
    <p class="st-notice st-notice--warn">{t("settings:machines.join.once")}</p>
    <p>{t("settings:lake.pools.add.runEach")}</p>
    <Show when={props.joins.error}>
      {(why) => (
        <p class="st-notice st-notice--error">
          {t("settings:lake.pools.add.stopped", { error: why() })}
        </p>
      )}
    </Show>
    <For each={props.joins.joins}>
      {(join) => {
        const secret = () =>
          join.outcome.kind === "command" ? join.outcome.command : join.outcome.token;
        return (
          <div class="st-command">
            <span class="st-field__label">
              {t("settings:lake.pools.add.forNode", {
                node: join.node,
                at: formatDateTime(join.outcome.expiresAt * 1000),
              })}
            </span>
            <pre class="st-mono st-command__text">{secret()}</pre>
            <CopyButton text={secret()} />
          </div>
        );
      }}
    </For>
    <div class="st-actions">
      <button type="button" class="fk-btn st-primary" onClick={() => props.onDone()}>
        {t("settings:machines.join.done")}
      </button>
    </div>
  </div>
);

/**
 * "Add a pool" (core decision 0108): the pool's name and its nodes, then
 * one join command per node, shown once. The answers, which hold the
 * tokens, live only in this component's state: never logged, stored or
 * put in a URL, and dropped when the panel closes; `onClosed` then reads
 * the pools again. While they are shown the panel closes only with its
 * button.
 */
export const AddLakePool: Component<{ api: MachinesApi; onClosed: () => void }> = (props) => {
  const [open, setOpen] = createSignal(false);
  const [joins, setJoins] = createSignal<PoolJoins>();
  const action = useAction();

  const close = () => {
    const issued = joins() !== undefined;
    setJoins(undefined);
    setOpen(false);
    if (issued) props.onClosed();
  };

  return (
    <>
      <button type="button" class="fk-btn st-primary" onClick={() => setOpen(true)}>
        {t("settings:lake.pools.add.button")}
      </button>
      <Modal
        open={open()}
        title={t("settings:lake.pools.add.button")}
        onClose={close}
        locked={action.busy() || joins() !== undefined}
      >
        <Show
          when={joins()}
          fallback={
            <PoolForm api={props.api} action={action} onIssued={setJoins} onCancel={close} />
          }
        >
          {(issued) => <PoolJoinsShown joins={issued()} onDone={close} />}
        </Show>
      </Modal>
    </>
  );
};
