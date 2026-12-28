import { createResource, createSignal, For, onCleanup, Show, type Component } from "solid-js";
import { ConfirmDialog } from "@knime-orchestador/feature-kit/ui";
import { SettingsApiError } from "./api";
import { NoticeBox, useAction } from "./common";
import { t } from "./i18n";
import {
  anySyncing,
  copyLine,
  copyTone,
  drbdActions,
  drbdConfirmBody,
  drbdDone,
  isFloatingAddress,
  roleLine,
  roleTone,
  spaceLine,
  warnings,
  type DrbdAction,
} from "./lakeDrbd";
import type { LakeDrbd, LakeDrbdNode, MachinesApi } from "./machinesApi";

/** How often the card asks again while a copy syncs or leaves. */
const EVERY_MS = 5_000;

/** One machine's row, with what the person may do to it. */
const NodeRow: Component<{
  node: LakeDrbdNode;
  all: LakeDrbdNode[];
  manages: boolean;
  busy: boolean;
  onAction: (node: LakeDrbdNode, action: DrbdAction) => void;
}> = (props) => (
  <tr>
    <td>
      <div class="st-mono">{props.node.machine}</div>
      <div class="table__muted">{t(`settings:lake.drbd.machineRole.${props.node.role}`)}</div>
    </td>
    <td>
      <span class={`badge st-badge--${roleTone(props.node)}`}>{roleLine(props.node)}</span>
    </td>
    <td>
      <span class={`badge st-badge--${copyTone(props.node)}`}>{copyLine(props.node)}</span>
    </td>
    <td class="table__muted">{spaceLine(props.node)}</td>
    <td class="st-linked__actions">
      <For each={drbdActions(props.node, props.all, props.manages)}>
        {(action) => (
          <>
            <button
              type="button"
              class="fk-btn fk-btn--sm"
              classList={{ "fk-btn--danger": action === "remove" }}
              disabled={props.busy}
              onClick={() => props.onAction(props.node, action)}
            >
              {t(`settings:lake.drbd.action.${action}`)}
            </button>{" "}
          </>
        )}
      </For>
    </td>
  </tr>
);

/** The lake's floating address, and changing it. */
const AddressForm: Component<{
  view: LakeDrbd;
  manages: boolean;
  busy: boolean;
  onSave: (address: string | null) => void;
}> = (props) => {
  const [text, setText] = createSignal(props.view.address ?? "");
  const valid = () => text().trim() === "" || isFloatingAddress(text());
  return (
    <div class="st-lake__address">
      <p class="st-help">
        {props.view.address
          ? t("settings:lake.drbd.address.set", { address: props.view.address })
          : t("settings:lake.drbd.address.none")}
      </p>
      <Show when={props.manages}>
        <form
          class="fk-controls st-lake__address-form"
          onSubmit={(e) => {
            e.preventDefault();
            if (valid()) props.onSave(text().trim() === "" ? null : text().trim());
          }}
        >
          <input
            class="st-input"
            aria-label={t("settings:lake.drbd.address.label")}
            placeholder="10.0.0.50/24"
            value={text()}
            onInput={(e) => setText(e.currentTarget.value)}
          />
          <button type="submit" class="fk-btn" disabled={props.busy || !valid()}>
            {t("settings:lake.drbd.address.save")}
          </button>
        </form>
        <Show when={!valid()}>
          <p class="st-notice st-notice--error">{t("settings:lake.drbd.address.invalid")}</p>
        </Show>
      </Show>
    </div>
  );
};

/**
 * Settings → Lake's copies (core decision 0109): each lake machine's copy
 * of the lake's disk (DRBD), which one holds the lake, how far a new
 * replica's sync went, the lake's floating address; switching the lake
 * away from the machine holding it and taking a machine out of the lake
 * (the first one too), each asked first. Read again every 5 s while a copy syncs or leaves.
 */
export const LakeDrbdCard: Component<{
  api: MachinesApi;
  manages: boolean;
  view?: LakeDrbd;
  onChanged: () => void;
}> = (props) => {
  const [asking, setAsking] = createSignal<{ node: LakeDrbdNode; action: DrbdAction }>();
  const row = useAction();

  const timer = setInterval(() => {
    if (anySyncing(props.view)) props.onChanged();
  }, EVERY_MS);
  onCleanup(() => clearInterval(timer));

  const act = (node: LakeDrbdNode, action: DrbdAction) =>
    row.run(async () => {
      await props.api.drbdAct(node.machine, action);
      props.onChanged();
      return drbdDone(action, node);
    });

  const confirm = () => {
    const asked = asking();
    if (asked) void act(asked.node, asked.action).finally(() => setAsking(undefined));
  };

  const save = (address: string | null) =>
    void row.run(async () => {
      await props.api.setLakeAddress(address);
      props.onChanged();
      return t("settings:lake.drbd.address.saved");
    });

  return (
    <div class="card">
      <h2 class="st-subtitle">{t("settings:lake.drbd.title")}</h2>
      <p>{t("settings:lake.drbd.intro")}</p>
      <p class="st-notice st-notice--warn">{t("settings:lake.drbd.notBackup")}</p>
      <NoticeBox notice={row.notice()} />
      <Show when={props.view}>
        {(view) => (
          <>
            <For each={warnings(view())}>
              {(line) => <p class="st-notice st-notice--warn">{line}</p>}
            </For>
            <div class="st-table-wrap">
              <table class="table">
                <thead>
                  <tr>
                    <th>{t("settings:lake.drbd.machine")}</th>
                    <th>{t("settings:lake.drbd.role.title")}</th>
                    <th>{t("settings:lake.drbd.copy.title")}</th>
                    <th>{t("settings:lake.drbd.space.title")}</th>
                    <th />
                  </tr>
                </thead>
                <tbody>
                  <For each={view().nodes.filter((n) => n.state !== "left")}>
                    {(node) => (
                      <NodeRow
                        node={node}
                        all={view().nodes}
                        manages={props.manages}
                        busy={row.busy()}
                        onAction={(n, a) => setAsking({ node: n, action: a })}
                      />
                    )}
                  </For>
                </tbody>
              </table>
            </div>
            <p class="table__muted">
              {view().tiebreaker
                ? t("settings:lake.drbd.tiebreaker.on")
                : t("settings:lake.drbd.tiebreaker.off")}
            </p>
            <AddressForm view={view()} manages={props.manages} busy={row.busy()} onSave={save} />
          </>
        )}
      </Show>
      <p class="table__muted">{t("settings:lake.drbd.addReplica")}</p>
      <p class="table__muted">{t("settings:lake.drbd.noPools")}</p>
      <ConfirmDialog
        open={asking() !== undefined}
        title={t(`settings:lake.drbd.confirm.${asking()?.action ?? "evict"}Title`)}
        message={(() => {
          const asked = asking();
          return asked ? drbdConfirmBody(asked.action, asked.node) : "";
        })()}
        confirmLabel={t(`settings:lake.drbd.action.${asking()?.action ?? "evict"}`)}
        pending={row.busy()}
        onCancel={() => setAsking(undefined)}
        onConfirm={confirm}
      />
    </div>
  );
};

/** The lake's copies, read once for the page: `undefined` while loading,
 *  the error's message when it failed. */
export function useLakeDrbd(api: () => MachinesApi) {
  const [view, { refetch }] = createResource(() => api().lakeDrbd());
  const error = () =>
    view.error instanceof SettingsApiError
      ? view.error.message
      : view.error
        ? t("settings:lake.drbd.loadError")
        : undefined;
  return { view, refetch, error };
}
