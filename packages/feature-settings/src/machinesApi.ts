/**
 * Settings → Machines's calls (decisions 0029 and 0066), through the typed
 * client over the API's contract: the machines and their changes of state,
 * and Settings → Lake's main lake, replica and replication, for whoever may do
 * `admin:ManageMachines`, which the API checks.
 */

import { createApiClient, type components } from "@knime-orchestador/api-client";
import { sessionExpired } from "@knime-orchestador/feature-kit";
import { SettingsApiError } from "./api";
import { t } from "./i18n";

export type Machine = components["schemas"]["MachineOut"];
export type MachinesList = components["schemas"]["MachinesOut"];
export type JoinToken = components["schemas"]["JoinTokenOut"];
export type ReplicaState = components["schemas"]["ReplicaStateOut"];
export type MainLakeState = components["schemas"]["MainLakeStateOut"];
export type Replication = components["schemas"]["ReplicationOut"];
export type WarehouseReplication = components["schemas"]["WarehouseReplicationOut"];
export type LakePool = components["schemas"]["LakePoolStateOut"];
export type LakePoolLive = components["schemas"]["LakePoolLiveOut"];
export type LakeDrbd = components["schemas"]["LakeDrbdOut"];
export type LakeMoveView = components["schemas"]["LakeMoveOut"];
export type LakeMove = components["schemas"]["LakeMoveStateOut"];
export type LakeRebalance = components["schemas"]["LakeRebalanceOut"];
export type LakeDrbdNode = components["schemas"]["LakeDrbdNodeOut"];
export type DataBuckets = components["schemas"]["DataBucketsOut"];
export type DataBucket = components["schemas"]["DataBucketOut"];
export type LifecycleRule = components["schemas"]["LifecycleRuleOut"];

/** What a person can do to a pool of the lake (core decision 0108). */
export type PoolAction = "decommission" | "cancel" | "remove";

/** What a person can do to a machine; each its own route. */
export type MachineAction = "approve" | "drain" | "retire";

type Answer<T> = { data?: T; error?: unknown; response: Response };

/** The `X-CSRF-Token` header the changes need, from the readable `csrf` cookie. */
function csrf(): Record<string, string> {
  const token = globalThis.document?.cookie
    .split("; ")
    .find((c) => c.startsWith("csrf="))
    ?.slice("csrf=".length);
  return token ? { "x-csrf-token": decodeURIComponent(token) } : {};
}

/** The data of a call, or a {@link SettingsApiError} with the API's message. */
async function done<T>(call: Promise<Answer<T>>): Promise<T> {
  const { data, error, response } = await call;
  if (response.status === 401) {
    sessionExpired();
    throw new SettingsApiError(401, t("settings:api.expired"));
  }
  if (!response.ok) {
    const body = (error ?? {}) as {
      message?: string;
      code?: string;
      fields?: Record<string, string>;
    };
    const fields = body.fields ?? {};
    // A validation error's own message is generic; its fields' are the API's.
    const message =
      response.status === 403
        ? t("settings:api.adminOnly")
        : (Object.values(fields)[0] ??
          body.message ??
          t("settings:api.error", { status: response.status }));
    throw new SettingsApiError(response.status, message, fields, body.code ?? "");
  }
  return data as T;
}

/** The calls, over a client (the tests give one of their own). */
export function machinesApiWith(client: ReturnType<typeof createApiClient>) {
  return {
    list: () => done(client.GET("/machines")),
    /** The roles the installed modules declare, which a machine may join with. */
    joinRoles: () => done(client.GET("/machines/join-roles")).then((r) => r.roles),
    /** A join token for one machine of `role`, shown once. */
    issueJoinToken: (role: string) =>
      done(client.POST("/machines/join-tokens", { body: { role }, headers: csrf() })),
    /** The lake replica's machine and what it answers now; no key. */
    replicaState: () => done(client.GET("/lake/replica/state")),
    /** Where the main lake is reached and what it answers now; no key. */
    mainState: () => done(client.GET("/lake/main/state")),
    /** Whether the replication can run, and each warehouse's last run; no key. */
    replication: () => done(client.GET("/lake/replication")),
    /** The lake's copies under DRBD (core decision 0109) and what each says. */
    lakeDrbd: () => done(client.GET("/lake/drbd")),
    /** Set (or clear, with null) the lake's floating address. */
    setLakeAddress: (address: string | null) =>
      done(client.PUT("/lake/drbd/address", { body: { address }, headers: csrf() })).then(() => {}),
    /** Switch the lake away from the machine holding it, or remove a replica. */
    drbdAct: (name: string, action: "evict" | "remove") => {
      const options = { params: { path: { name } }, headers: csrf() };
      return action === "evict"
        ? done(client.POST("/lake/drbd/nodes/{name}/evict", options)).then(() => {})
        : done(client.POST("/lake/drbd/nodes/{name}/remove", options)).then(() => {});
    },
    /** The lake's pools and what the lake says of each now. */
    lakePools: () => done(client.GET("/lake/pools")),
    /**
     * A join token for the node `node` of the lake pool `pool`, shown once;
     * `nodes` plans the pool with its first token.
     */
    issuePoolToken: (pool: string, node: string, nodes?: string[]) =>
      done(
        client.POST("/machines/join-tokens", {
          body: { role: "lake", pool, node, ...(nodes ? { nodes } : {}) },
          headers: csrf(),
        }),
      ),
    /** The lake's move into pools (core decision 0110), and the size advice. */
    lakeMove: () => done(client.GET("/lake/move")),
    /** The move asked: its pool of four planned, its nodes then join. */
    startMove: (pool: string, nodes: string[]) =>
      done(client.POST("/lake/move", { body: { pool, nodes }, headers: csrf() })),
    /** The move given up before the switch. */
    abortMove: () => done(client.POST("/lake/move/abort", { headers: csrf() })),
    /** The rebalance across the pools and their spread. */
    lakeRebalance: () => done(client.GET("/lake/rebalance")),
    /** A rebalance started, or asked to stop. */
    rebalanceAct: (action: "start" | "stop") =>
      action === "start"
        ? done(client.POST("/lake/rebalance/start", { headers: csrf() }))
        : done(client.POST("/lake/rebalance/stop", { headers: csrf() })),
    /** The lake's buckets and its data buckets (quality decision 0114, 2026-12-22). */
    dataBuckets: () => done(client.GET("/lake/data-buckets")),
    /** A bucket marked as a data bucket, made in the lake first with `create`. */
    markDataBucket: (bucket: string, create: boolean) =>
      done(client.POST("/lake/data-buckets", { body: { bucket, create }, headers: csrf() })).then(
        () => {},
      ),
    /** A data bucket marked for layers (quality decision 0114, layers per bucket). */
    markLayers: (bucket: string) =>
      done(
        client.POST("/lake/data-buckets/{bucket}/layers", {
          params: { path: { bucket } },
          headers: csrf(),
        }),
      ).then(() => {}),
    /** A data bucket's mark removed (refused while a source reads it or it holds tables). */
    unmarkDataBucket: (bucket: string) =>
      done(
        client.DELETE("/lake/data-buckets/{bucket}", {
          params: { path: { bucket } },
          headers: csrf(),
        }),
      ).then(() => {}),
    /** Start, cancel a pool's decommission, or take the pool out once complete. */
    poolAct: (name: string, action: PoolAction) => {
      const options = { params: { path: { name } }, headers: csrf() };
      switch (action) {
        case "decommission":
          return done(client.POST("/lake/pools/{name}/decommission", options)).then(() => {});
        case "cancel":
          return done(client.POST("/lake/pools/{name}/cancel", options)).then(() => {});
        case "remove":
          return done(client.POST("/lake/pools/{name}/remove", options)).then(() => {});
      }
    },
    act: (id: string, action: MachineAction) => {
      const options = { params: { path: { id } }, headers: csrf() };
      switch (action) {
        case "approve":
          return done(client.POST("/machines/{id}/approve", options));
        case "drain":
          return done(client.POST("/machines/{id}/drain", options));
        case "retire":
          return done(client.POST("/machines/{id}/retire", options));
      }
    },
  };
}

export type MachinesApi = ReturnType<typeof machinesApiWith>;

/** The calls over the application's own client. */
export const machinesApi = machinesApiWith(createApiClient());

/**
 * What a person may do to a machine in its state: approve a pending one,
 * drain an approved one, retire any not retired yet (0066 point 4); nothing
 * without `admin:ManageMachines`.
 */
export function machineActions(state: string, manages: boolean): MachineAction[] {
  if (!manages) return [];
  switch (state) {
    case "pending":
      return ["approve", "retire"];
    case "approved":
      return ["drain", "retire"];
    case "draining":
      return ["retire"];
    default:
      return [];
  }
}

/** Do `action` on a machine, then read the list again. */
export async function actOn(
  api: MachinesApi,
  machine: Machine,
  action: MachineAction,
  refresh: () => unknown,
): Promise<string> {
  await api.act(machine.id, action);
  await refresh();
  return t(`settings:machines.done.${action}`, { name: machine.name });
}
