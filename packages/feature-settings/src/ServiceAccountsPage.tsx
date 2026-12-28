import "./settings.css";
import { createResource, createSignal, For, Show, type Component } from "solid-js";
import { ConfirmDialog } from "@knime-orchestador/feature-kit/ui";
import { iamApi, SettingsApiError, type ServiceAccount, type ServiceAccountToken } from "./api";
import { CopyButton, NoticeBox, Panel, useAction } from "./common";
import { t } from "./i18n";
import { CardIcon } from "./CardIcon";
import { PolicyChips } from "./iam";
import { serviceAccountState } from "./serviceAccounts";
import { NewServiceAccount } from "./NewServiceAccount";

const dateTime = (iso: string | null) => (iso ? new Date(iso).toLocaleString() : "—");

/** What a confirmation is about: a new token, or removing the account. */
type Asked = { what: "rotate" | "delete"; sa: ServiceAccount };

/** The token just made or replaced, shown once. */
const TokenOnce: Component<{ shown: ServiceAccountToken; onDone: () => void }> = (props) => (
  <div class="st-notice st-notice--warn st-token" role="status">
    <p>{t("settings:serviceAccounts.tokenOnce", { name: props.shown.name })}</p>
    <code class="st-mono">{props.shown.token}</code> <CopyButton text={props.shown.token} />{" "}
    <button type="button" class="fk-btn fk-btn--sm" onClick={() => props.onDone()}>
      {t("settings:serviceAccounts.done")}
    </button>
  </div>
);

/** One account's row: name and key, state, owner, policies, last use, actions. */
const Row: Component<{
  sa: ServiceAccount;
  busy: boolean;
  onAsk: (asked: Asked) => void;
  onToggle: (sa: ServiceAccount) => void;
}> = (props) => {
  const state = () => serviceAccountState(props.sa);
  return (
    <tr>
      <td>
        <div>{props.sa.name}</div>
        <div class="table__muted st-mono">{props.sa.access_key}</div>
        <Show when={props.sa.expires_at}>
          <div class="table__muted">
            {t("settings:serviceAccounts.expires", { at: dateTime(props.sa.expires_at) })}
          </div>
        </Show>
      </td>
      <td>
        <span class="badge" classList={{ "badge--muted": state() !== "active" }}>
          {t(`settings:serviceAccounts.state.${state()}`)}
        </span>
      </td>
      <td>{props.sa.owner_email}</td>
      <td>
        <PolicyChips
          names={props.sa.policies}
          empty={t("settings:serviceAccounts.ownerPolicies")}
        />
      </td>
      <td class="table__muted">
        <div>{dateTime(props.sa.last_used_at)}</div>
        <Show when={props.sa.rotated_at}>
          <div>
            {t("settings:serviceAccounts.rotatedAt", { at: dateTime(props.sa.rotated_at) })}
          </div>
        </Show>
      </td>
      <td class="st-linked__actions">
        <button
          type="button"
          class="fk-btn fk-btn--sm"
          disabled={props.busy}
          onClick={() => props.onAsk({ what: "rotate", sa: props.sa })}
        >
          {t("settings:serviceAccounts.rotate")}
        </button>
        <button
          type="button"
          class="fk-btn fk-btn--sm"
          disabled={props.busy}
          onClick={() => props.onToggle(props.sa)}
        >
          {props.sa.disabled_at
            ? t("settings:serviceAccounts.enable")
            : t("settings:serviceAccounts.disable")}
        </button>
        <button
          type="button"
          class="fk-btn fk-btn--sm fk-btn--danger"
          disabled={props.busy}
          onClick={() => props.onAsk({ what: "delete", sa: props.sa })}
        >
          {t("settings:users.delete")}
        </button>
      </td>
    </tr>
  );
};

/** The accounts' table, or a line saying there are none. */
const AccountsTable: Component<{
  items: ServiceAccount[];
  busy: boolean;
  onAsk: (asked: Asked) => void;
  onToggle: (sa: ServiceAccount) => void;
}> = (props) => (
  <div class="card">
    <Show
      when={props.items.length > 0}
      fallback={<p class="table__muted">{t("settings:serviceAccounts.empty")}</p>}
    >
      <table class="table">
        <thead>
          <tr>
            <th>{t("settings:serviceAccounts.name")}</th>
            <th>{t("settings:serviceAccounts.stateLabel")}</th>
            <th>{t("settings:serviceAccounts.owner")}</th>
            <th>{t("settings:serviceAccounts.policies")}</th>
            <th>{t("settings:serviceAccounts.lastUsed")}</th>
            <th />
          </tr>
        </thead>
        <tbody>
          <For each={props.items}>
            {(sa) => (
              <Row sa={sa} busy={props.busy} onAsk={props.onAsk} onToggle={props.onToggle} />
            )}
          </For>
        </tbody>
      </table>
    </Show>
  </div>
);

/** The confirmation of a new token or of a removal. */
const AskDialog: Component<{
  asked: Asked | undefined;
  pending: boolean;
  onCancel: () => void;
  onConfirm: () => void;
}> = (props) => {
  const rotating = () => props.asked?.what === "rotate";
  const name = () => props.asked?.sa.name ?? "";
  return (
    <ConfirmDialog
      open={props.asked !== undefined}
      title={
        rotating()
          ? t("settings:serviceAccounts.rotateTitle")
          : t("settings:serviceAccounts.confirmTitle")
      }
      message={
        rotating()
          ? t("settings:serviceAccounts.rotateBody", { name: name() })
          : t("settings:serviceAccounts.confirmBody", { name: name() })
      }
      confirmLabel={rotating() ? t("settings:serviceAccounts.rotate") : t("settings:users.delete")}
      pending={props.pending}
      onCancel={() => props.onCancel()}
      onConfirm={() => props.onConfirm()}
    />
  );
};

/**
 * Settings → Service accounts (ADR 0016; quality decision 0114): tokens for
 * integrations, scripts and an entity's ETL, which call the API or a
 * module's routes with `Authorization: Bearer <token>`. Each belongs to
 * whoever creates it and can do at most what they can; with policies of its
 * own, only what both allow. The token is shown once, when made or
 * replaced; an account may be disabled and enabled again, or removed.
 */
export const ServiceAccountsPage: Component<{ embedded?: boolean }> = (props) => {
  const [list, { refetch }] = createResource(iamApi.serviceAccounts);
  const [creating, setCreating] = createSignal(false);
  const [shown, setShown] = createSignal<ServiceAccountToken>();
  const [asked, setAsked] = createSignal<Asked>();
  const row = useAction();

  const created = async (token: ServiceAccountToken) => {
    setCreating(false);
    setShown(token);
    await refetch();
  };

  const confirm = () => {
    const a = asked();
    if (!a) return;
    void row
      .run(async () => {
        if (a.what === "rotate") {
          setShown(await iamApi.rotateServiceAccount(a.sa.id));
          await refetch();
          return t("settings:serviceAccounts.rotated", { name: a.sa.name });
        }
        await iamApi.deleteServiceAccount(a.sa.id);
        await refetch();
        return t("settings:serviceAccounts.deleted", { name: a.sa.name });
      })
      .finally(() => setAsked(undefined));
  };

  const toggle = (sa: ServiceAccount) => {
    const disable = !sa.disabled_at;
    void row.run(async () => {
      await iamApi.setServiceAccountDisabled(sa.id, disable);
      await refetch();
      return t(`settings:serviceAccounts.${disable ? "disabled" : "enabled"}`, { name: sa.name });
    });
  };

  return (
    <Panel
      embedded={props.embedded}
      title={t("settings:serviceAccounts.title")}
      subtitle={t("settings:serviceAccounts.subtitle")}
    >
      <Show when={list.error}>
        <p class="st-notice st-notice--error">
          {list.error instanceof SettingsApiError
            ? list.error.message
            : t("settings:serviceAccounts.loadError")}
        </p>
      </Show>
      <div class="st-toolbar">
        <button
          type="button"
          class="fk-btn st-primary st-toolbar__button"
          onClick={() => setCreating(true)}
        >
          <CardIcon name="key" size={18} />
          {t("settings:serviceAccounts.new")}
        </button>
      </div>
      <Show when={shown()}>
        {(s) => <TokenOnce shown={s()} onDone={() => setShown(undefined)} />}
      </Show>
      <NoticeBox notice={row.notice()} />
      <Show when={list()}>
        {(items) => (
          <AccountsTable items={items()} busy={row.busy()} onAsk={setAsked} onToggle={toggle} />
        )}
      </Show>

      <NewServiceAccount
        open={creating()}
        onClose={() => setCreating(false)}
        onCreated={(token) => void created(token)}
      />

      <AskDialog
        asked={asked()}
        pending={row.busy()}
        onCancel={() => setAsked(undefined)}
        onConfirm={confirm}
      />
    </Panel>
  );
};
