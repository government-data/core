import { createResource, createSignal, Show, type Component } from "solid-js";
import { Modal } from "@knime-orchestador/feature-kit/ui";
import { iamApi, may, meApi, type ServiceAccountToken } from "./api";
import { Field, NoticeBox, useAction } from "./common";
import { t } from "./i18n";
import { PolicyChecks } from "./iam";
import { expiryOfDay } from "./serviceAccounts";

/**
 * The form that makes a service account for oneself: a name, an optional
 * expiry and its own policies (none: its owner's). The answer carries its
 * token, handed to `onCreated` to show once.
 */
export const NewServiceAccount: Component<{
  open: boolean;
  onClose: () => void;
  onCreated: (token: ServiceAccountToken) => void;
}> = (props) => {
  // Whoever cannot list the policies (`admin:ManagePolicies` or
  // `admin:ManageUsers`, as the API checks) creates them without (their own
  // rights): never asked for them, so no refusal behind the page.
  const [me] = createResource(() => meApi().catch(() => undefined));
  const lists = () => {
    const m = me();
    return m && (may(m, "admin:ManagePolicies") || may(m, "admin:ManageUsers")) ? true : undefined;
  };
  const [policies] = createResource(lists, () => iamApi.policies().catch(() => []));
  const [name, setName] = createSignal("");
  const [expires, setExpires] = createSignal("");
  const [chosen, setChosen] = createSignal<string[]>([]);
  const save = useAction();

  const close = () => {
    setName("");
    setExpires("");
    setChosen([]);
    props.onClose();
  };

  const submit = (e: Event) => {
    e.preventDefault();
    void save.run(async () => {
      const created = await iamApi.createServiceAccount({
        name: name().trim(),
        policies: chosen(),
        expires_at: expiryOfDay(expires()),
      });
      setName("");
      setExpires("");
      setChosen([]);
      props.onCreated(created);
    });
  };

  return (
    <Modal
      open={props.open}
      title={t("settings:serviceAccounts.new")}
      onClose={close}
      locked={save.busy()}
    >
      <form class="st-form" onSubmit={submit}>
        <div class="st-row">
          <Field label={t("settings:serviceAccounts.name")} error={save.fields().name}>
            <input required value={name()} onInput={(e) => setName(e.currentTarget.value)} />
          </Field>
          <Field
            label={t("settings:serviceAccounts.expiresAt")}
            error={save.fields().expires_at}
            hint={t("settings:serviceAccounts.expiresHint")}
          >
            <input
              type="date"
              value={expires()}
              onInput={(e) => setExpires(e.currentTarget.value)}
            />
          </Field>
        </div>
        <Show when={(policies() ?? []).length > 0}>
          <fieldset class="st-capabilities">
            <legend>{t("settings:serviceAccounts.policies")}</legend>
            <p class="table__muted">{t("settings:serviceAccounts.policiesHint")}</p>
            <PolicyChecks policies={policies() ?? []} chosen={chosen()} onChange={setChosen} />
          </fieldset>
        </Show>
        <NoticeBox notice={save.notice()} />
        <div class="st-actions">
          <button type="button" class="fk-btn" disabled={save.busy()} onClick={close}>
            {t("settings:users.cancel")}
          </button>
          <button type="submit" class="fk-btn st-primary" disabled={save.busy()}>
            {save.busy() ? t("settings:users.saving") : t("settings:serviceAccounts.create")}
          </button>
        </div>
      </form>
    </Modal>
  );
};
