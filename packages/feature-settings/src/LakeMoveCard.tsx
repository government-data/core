import { createSignal, onCleanup, Show, type Component } from "solid-js";
import { ConfirmDialog, Modal } from "@knime-orchestador/feature-kit/ui";
import { AddLakePool, PoolJoinsShown } from "./AddLakePool";
import { NoticeBox, useAction } from "./common";
import { t } from "./i18n";
import { abortable, adviceLine, leavingLine, moveLine, moveStage } from "./lakeMove";
import { requestPoolJoin, type PoolJoins } from "./lakePools";
import type { LakeMoveView, MachinesApi } from "./machinesApi";

/** How often the card asks again while a move is under way. */
const EVERY_MS = 10_000;

/** The advice on the lake's size before a move, or the move's state. */
const MoveShown: Component<{ view: LakeMoveView }> = (props) => {
  const advice = () => adviceLine(props.view);
  return (
    <Show
      when={moveStage(props.view) === "none" ? undefined : props.view.move}
      fallback={
        <>
          <p class={advice().warn ? "st-notice st-notice--warn" : "table__muted"}>
            {advice().text}
          </p>
          <Show when={props.view.move}>{(m) => <p class="table__muted">{moveLine(m())}</p>}</Show>
        </>
      }
    >
      {(m) => (
        <>
          <p class="st-notice">{moveLine(m())}</p>
          <Show when={m().progress}>
            <p class="table__muted">{m().progress}</p>
          </Show>
          <Show when={m().error}>
            {(why) => (
              <p class="st-notice st-notice--warn">
                {t("settings:lake.move.error", { error: why() })}
              </p>
            )}
          </Show>
        </>
      )}
    </Show>
  );
};

/**
 * Settings → Lake, the move into pools (core decision 0110): the lake's
 * size against the size the move is advised at; "Move into a pool" (its
 * name and four machines, then a join command per machine, shown once);
 * the move's state, its last step and error while it runs, the join
 * commands again while its machines are awaited, and giving it up before
 * the switch. Read again every 10 s while a move is under way.
 */
export const LakeMoveCard: Component<{
  api: MachinesApi;
  manages: boolean;
  view?: LakeMoveView;
  onChanged: () => void;
}> = (props) => {
  const [asking, setAsking] = createSignal(false);
  const [joins, setJoins] = createSignal<PoolJoins>();
  const row = useAction();
  const current = () => props.view?.move ?? undefined;

  const timer = setInterval(() => {
    const busy = moveStage(props.view) === "moving" || current()?.state === "switched";
    if (busy || props.view?.leaving) props.onChanged();
  }, EVERY_MS);
  onCleanup(() => clearInterval(timer));

  const abort = () =>
    void row
      .run(async () => {
        await props.api.abortMove();
        props.onChanged();
        return t("settings:lake.move.aborted");
      })
      .finally(() => setAsking(false));

  // The machines still awaited are the pool's waiting nodes.
  const join = (pool: string) =>
    row.run(async () => {
      const pools = await props.api.lakePools();
      const waiting = pools.pools.find((p) => p.name === pool)?.waiting_nodes ?? [];
      if (waiting.length === 0) return t("settings:lake.move.noneWaiting");
      setJoins(await requestPoolJoin(props.api, pool, waiting, false));
    });

  const closeJoins = () => {
    setJoins(undefined);
    props.onChanged();
  };

  return (
    <div class="card">
      <h2 class="st-subtitle">{t("settings:lake.move.title")}</h2>
      <p>{t("settings:lake.move.intro")}</p>
      <Show when={props.view}>{(view) => <MoveShown view={view()} />}</Show>
      <Show when={props.view?.leaving}>
        {(leaving) => <p class="st-notice st-notice--warn">{leavingLine(leaving())}</p>}
      </Show>
      <NoticeBox notice={row.notice()} />
      <Show when={props.manages}>
        <div class="st-actions">
          <Show when={moveStage(props.view) === "none"}>
            <AddLakePool api={props.api} move onClosed={props.onChanged} />
          </Show>
          <Show when={current()?.state === "planned"}>
            <button
              type="button"
              class="fk-btn"
              disabled={row.busy()}
              onClick={() => void join(current()?.pool ?? "")}
            >
              {t("settings:lake.pools.action.join")}
            </button>
          </Show>
          <Show when={abortable(current())}>
            <button
              type="button"
              class="fk-btn fk-btn--danger"
              disabled={row.busy()}
              onClick={() => setAsking(true)}
            >
              {t("settings:lake.move.abort")}
            </button>
          </Show>
        </div>
      </Show>
      <ConfirmDialog
        open={asking()}
        title={t("settings:lake.move.abortTitle")}
        message={t("settings:lake.move.abortBody", { pool: current()?.pool ?? "" })}
        confirmLabel={t("settings:lake.move.abort")}
        pending={row.busy()}
        onCancel={() => setAsking(false)}
        onConfirm={abort}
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
