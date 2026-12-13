import "./settings.css";
import { createResource, Show, type Component } from "solid-js";
import { may, meApi, SettingsApiError } from "./api";
import { Panel } from "./common";
import { t } from "./i18n";
import { lakeSubtitle } from "./lakeDrbd";
import { mainLine } from "./lakeMain";
import { replicaLine, type ReplicaLine } from "./lakeReplica";
import { LakeDrbdCard, useLakeDrbd } from "./LakeDrbdCard";
import { LakePoolsCard } from "./LakePoolsCard";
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
 * of 2026-12-01; core decision 0109): the main lake and what it answers its
 * adapter; with its disk under DRBD, its copies (each lake machine's, the
 * replicas', the floating address). A lake that does not run DRBD (an
 * older install) keeps its pools (core decision 0108), the replica and the
 * bucket replication the application configures; a lake on DRBD never has
 * pools (it grows with its machines' disk), so their card is not shown. No key reaches this
 * page: each lake's adapter keeps its own admin user.
 */
export const LakePage: Component<{ api?: MachinesApi }> = (props) => {
  const api = () => props.api ?? machinesApi;
  const [me] = createResource(meApi);
  const drbd = useLakeDrbd(api);
  const onDrbd = () => (drbd.view.latest?.nodes.length ?? 0) > 0;
  const manages = () => may(me(), "admin:ManageMachines");
  const subtitle = () => lakeSubtitle(drbd.view.latest);

  return (
    <Panel title={t("settings:lake.title")} subtitle={subtitle()}>
      <StateCard texts="main" load={async () => mainLine(await api().mainState())} />
      <Show when={drbd.error()}>{(why) => <p class="st-notice st-notice--error">{why()}</p>}</Show>
      <Show when={onDrbd()}>
        <LakeDrbdCard
          api={api()}
          manages={manages()}
          view={drbd.view.latest}
          onChanged={() => void drbd.refetch()}
        />
      </Show>
      <Show when={drbd.view.state === "ready" && !onDrbd()}>
        <LakePoolsCard api={api()} manages={manages()} />
        <StateCard texts="replica" load={async () => replicaLine(await api().replicaState())} />
        <LakeReplicationCard api={api()} />
      </Show>
    </Panel>
  );
};
