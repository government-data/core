import "./settings.css";
import { createResource, Show, type Component } from "solid-js";
import { may, meApi, SettingsApiError } from "./api";
import { Panel } from "./common";
import { t } from "./i18n";
import { mainLine } from "./lakeMain";
import { replicaLine, type ReplicaLine } from "./lakeReplica";
import { LakeDataBucketsCard } from "./LakeDataBucketsCard";
import { LakeDrbdCard, useLakeDrbd } from "./LakeDrbdCard";
import { moveStage } from "./lakeMove";
import { LakeMoveCard } from "./LakeMoveCard";
import { LakePoolsCard } from "./LakePoolsCard";
import { LakeRebalanceCard } from "./LakeRebalanceCard";
import { LakeReplicationCard } from "./LakeReplicationCard";
import { machinesApi, type MachinesApi } from "./machinesApi";

/** What a lake answered, one line, asked again on demand. */
const StateCard: Component<{
  texts: "main" | "replica";
  load: () => Promise<ReplicaLine>;
}> = (props) => {
  const [state, { refetch }] = createResource(props.load);
  return (
    <div class="card">
      <h2 class="st-subtitle">{t(`settings:lake.${props.texts}.title`)}</h2>
      <p>{t(`settings:lake.${props.texts}.intro`)}</p>
      <Show when={state.error}>
        <p class="st-notice st-notice--error">
          {state.error instanceof SettingsApiError
            ? state.error.message
            : t(`settings:lake.${props.texts}.loadError`)}
        </p>
      </Show>
      <Show when={state.latest}>
        {(line) => {
          // The plain notice reads as success; the others have their own.
          const tone = () => (line().tone === "ok" ? "" : ` st-notice--${line().tone}`);
          return <p class={`st-notice${tone()}`}>{line().text}</p>;
        }}
      </Show>
      <div class="st-actions">
        <button type="button" class="fk-btn" disabled={state.loading} onClick={() => refetch()}>
          {state.loading ? t("settings:lake.replica.checking") : t("settings:lake.replica.check")}
        </button>
      </div>
    </div>
  );
};

/**
 * Settings → Lake (decisions 0028, 0029 and 0066 step 11; 0078, amendment
 * of 2026-12-01; core decisions 0109 and 0110): the main lake and what it
 * answers its adapter. A lake on DRBD shows its copies and the move into
 * pools (advised near its size limit); once moved, the pools (their space,
 * pools of four added after, decommissions) and the rebalance, with the
 * copies while the old machines wait to be retired. A lake that does not
 * run DRBD (an older install) moves the same way and, until it does, keeps
 * the replica and the bucket replication the application configures. No key
 * reaches this page: each lake's adapter keeps its own admin user.
 */
export const LakePage: Component<{ api?: MachinesApi }> = (props) => {
  const api = () => props.api ?? machinesApi;
  const [me] = createResource(meApi);
  const drbd = useLakeDrbd(api);
  const [move, { refetch: refetchMove }] = createResource(() => api().lakeMove());
  const onDrbd = () => (drbd.view.latest?.nodes.length ?? 0) > 0;
  const stage = () => moveStage(move.latest);
  // Whether the move was read once: until then a lake moved into pools
  // would show (and ask for) the replica's cards for a moment.
  const moveKnown = () => move.state !== "unresolved" && move.state !== "pending";
  const manages = () => may(me(), "admin:ManageMachines");
  const changed = () => {
    void refetchMove();
    void drbd.refetch();
  };

  return (
    <Panel title={t("settings:lake.title")} subtitle={t("settings:lake.subtitle")}>
      <div class="st-lake">
        <StateCard texts="main" load={async () => mainLine(await api().mainState())} />
        <Show when={drbd.error()}>
          {(why) => <p class="st-notice st-notice--error">{why()}</p>}
        </Show>
        <Show when={drbd.view.state === "ready" || stage() !== "none"}>
          <LakeMoveCard api={api()} manages={manages()} view={move.latest} onChanged={changed} />
        </Show>
        <Show when={stage() === "moved"}>
          <LakePoolsCard api={api()} manages={manages()} />
          <LakeRebalanceCard api={api()} manages={manages()} />
        </Show>
        <Show when={onDrbd()}>
          <LakeDrbdCard
            api={api()}
            manages={manages()}
            view={drbd.view.latest}
            onChanged={() => void drbd.refetch()}
          />
        </Show>
        <LakeDataBucketsCard api={api()} manages={manages()} />
        <Show when={drbd.view.state === "ready" && moveKnown() && !onDrbd() && stage() === "none"}>
          <StateCard texts="replica" load={async () => replicaLine(await api().replicaState())} />
          <LakeReplicationCard api={api()} />
        </Show>
      </div>
    </Panel>
  );
};
