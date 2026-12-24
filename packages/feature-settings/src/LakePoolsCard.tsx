import { createResource, createSignal, For, onCleanup, Show, type Component } from "solid-js";
import { ConfirmDialog, Modal } from "@knime-orchestador/feature-kit/ui";
import { formatDateTime } from "@knime-orchestador/i18n";
import { SettingsApiError } from "./api";
import { AddLakePool, PoolJoinsShown } from "./AddLakePool";
import { NoticeBox, useAction } from "./common";
import { t } from "./i18n";
import {
  anyRunning,
  poolActions,
  poolDone,
  poolStateLine,
  requestPoolJoin,
  usageLine,
  type PoolJoins,
} from "./lakePools";
import type { LakePool, MachinesApi, PoolAction } from "./machinesApi";

/** How often the page asks again while a decommission runs. */
const EVERY_MS = 10_000;

/** One pool's row, with what the person may do to it. */
const PoolRow: Component<{
  pool: LakePool;
  manages: boolean;
  busy: boolean;
  onAction: (pool: LakePool, action: PoolAction) => void;
  onJoin: (pool: LakePool) => void;
}> = (props) => (
  <tr>
    <td>
      <div class="st-mono">{props.pool.name}</div>
      <Show when={props.pool.formed_at}>
        {(at) => (
          <div class="table__muted">
            {t("settings:lake.pools.since", { at: formatDateTime(at() * 1000) })}
          </div>
        )}
      </Show>
    </td>
    <td class="st-mono">{props.pool.nodes.join(", ")}</td>
    <td>{props.pool.drives ?? "—"}</td>
    <td>{poolStateLine(props.pool)}</td>
    <td class="table__muted">{usageLine(props.pool.live)}</td>
    <td class="st-linked__actions">
      <Show
        when={props.manages && props.pool.phase === "waiting" && props.pool.waiting === "nodes"}
      >
        <button
          type="button"
          class="fk-btn fk-btn--sm"
          disabled={props.busy}
          onClick={() => props.onJoin(props.pool)}
        >
          {t("settings:lake.pools.action.join")}
        </button>{" "}
      </Show>
      <For each={poolActions(props.pool, props.manages)}>
        {(action) => (
          <>
            <button
              type="button"
              class="fk-btn fk-btn--sm"
              classList={{ "fk-btn--danger": action !== "cancel" }}
              disabled={props.busy}
              onClick={() => props.onAction(props.pool, action)}
            >
              {t(`settings:lake.pools.action.${action}`)}
            </button>{" "}
          </>
        )}
      </For>
    </td>
  </tr>
);

/** Every pool's row, or a line when there is none. */
const PoolsTable: Component<{
  pools: LakePool[];
  manages: boolean;
  busy: boolean;
  onAction: (pool: LakePool, action: PoolAction) => void;
  onJoin: (pool: LakePool) => void;
}> = (props) => (
  <Show
    when={props.pools.length > 0}
    fallback={<p class="table__muted">{t("settings:lake.pools.none")}</p>}
  >
    <div class="st-table-wrap">
      <table class="table">
        <thead>
          <tr>
            <th>{t("settings:lake.pools.name")}</th>
            <th>{t("settings:lake.pools.nodes")}</th>
            <th>{t("settings:lake.pools.drives")}</th>
            <th>{t("settings:lake.pools.state")}</th>
            <th>{t("settings:lake.pools.space")}</th>
            <th />
          </tr>
        </thead>
        <tbody>
          <For each={props.pools}>
            {(pool) => (
              <PoolRow
                pool={pool}
                manages={props.manages}
                busy={props.busy}
                onAction={props.onAction}
                onJoin={props.onJoin}
              />
            )}
          </For>
        </tbody>
      </table>
    </div>
  </Show>
);

/**
 * Settings → Lake's pools (core decision 0108): the main pool and those
 * added beside it, each with its nodes, drives, state, space and
 * decommission as the lake says it; adding a pool (a join command per
 * node), taking one out (its decommission, asked first) and removing it
 * from the lake once complete, after which its machines are retired in
 * Settings → Machines. Read again every 10 s while a decommission runs.
 */
export const LakePoolsCard: Component<{ api: MachinesApi; manages: boolean }> = (props) => {
  const [pools, { refetch }] = createResource(() => props.api.lakePools());
  const [asking, setAsking] = createSignal<{ pool: LakePool; action: PoolAction }>();
  const [joins, setJoins] = createSignal<PoolJoins>();
  const row = useAction();

  const timer = setInterval(() => {
    if (anyRunning(pools.latest?.pools ?? [])) void refetch();
  }, EVERY_MS);
  onCleanup(() => clearInterval(timer));

  const act = (pool: LakePool, action: PoolAction) =>
    row.run(async () => {
      await props.api.poolAct(pool.name, action);
      await refetch();
      return poolDone(action, pool.name);
    });

  const onAction = (pool: LakePool, action: PoolAction) => {
    if (action === "cancel") void act(pool, action);
    else setAsking({ pool, action });
  };

  const confirm = () => {
    const asked = asking();
    if (asked) void act(asked.pool, asked.action).finally(() => setAsking(undefined));
  };

  const join = (pool: LakePool) =>
    row.run(async () => {
      setJoins(await requestPoolJoin(props.api, pool.name, pool.waiting_nodes, false));
    });

  const closeJoins = () => {
    setJoins(undefined);
    void refetch();
  };

  return (
    <div class="card">
      <h2 class="st-subtitle">{t("settings:lake.pools.title")}</h2>
      <p>{t("settings:lake.pools.intro")}</p>
      <Show when={pools.error}>
        <p class="st-notice st-notice--error">
          {pools.error instanceof SettingsApiError
            ? pools.error.message
            : t("settings:lake.pools.loadError")}
        </p>
      </Show>
      <Show when={pools.latest?.lake_error}>
        {(why) => (
          <p class="st-notice st-notice--warn">
            {t("settings:lake.pools.lakeSilent", { detail: why() })}
          </p>
        )}
      </Show>
      <NoticeBox notice={row.notice()} />
      <Show when={pools.latest}>
        {(data) => (
          <PoolsTable
            pools={data().pools}
            manages={props.manages}
            busy={row.busy()}
            onAction={onAction}
            onJoin={(p) => void join(p)}
          />
        )}
      </Show>
      <div class="st-actions">
        <button type="button" class="fk-btn" disabled={pools.loading} onClick={() => refetch()}>
          {pools.loading ? t("settings:lake.replica.checking") : t("settings:lake.replica.check")}
        </button>
        <Show when={props.manages}>
          <AddLakePool api={props.api} onClosed={() => void refetch()} />
        </Show>
      </div>
      <ConfirmDialog
        open={asking() !== undefined}
        title={t(`settings:lake.pools.confirm.${asking()?.action ?? "decommission"}Title`)}
        message={t(`settings:lake.pools.confirm.${asking()?.action ?? "decommission"}Body`, {
          name: asking()?.pool.name ?? "",
        })}
        confirmLabel={t(`settings:lake.pools.action.${asking()?.action ?? "decommission"}`)}
        pending={row.busy()}
        onCancel={() => setAsking(undefined)}
        onConfirm={confirm}
      />
      <Modal
        open={joins() !== undefined}
        title={t("settings:lake.pools.action.join")}
        onClose={closeJoins}
        locked
      >
        <Show when={joins()}>
          {(issued) => <PoolJoinsShown joins={issued()} onDone={closeJoins} />}
        </Show>
      </Modal>
    </div>
  );
};
