import { createSignal, For, onCleanup, Show, type Component } from "solid-js";
import { formatDateTime } from "@knime-orchestador/i18n";
import { archiveInSums, ordersRunning, toBase64 } from "./configuration";
import { configurationApi, type ConfigOrder } from "./configurationApi";
import { useStep } from "./configurationStep";
import { NoticeBox } from "./common";
import { t } from "./i18n";

/** What an order was, in a line. */
function what(o: ConfigOrder): string {
  if (o.kind === "upload") return t("settings:configuration.orders.upload", { name: o.name ?? "" });
  return t("settings:configuration.orders.seed", {
    source: o.seed?.source ?? t("settings:configuration.seed.allSources"),
    server: o.seed?.server ?? "",
  });
}

/** One order, its outcome and the lines the agent kept. */
const OrderRow: Component<{ order: ConfigOrder }> = (props) => {
  const o = () => props.order;
  const failed = () => ["failed", "lost", "expired"].includes(o().state);
  return (
    <li>
      <span
        class="badge"
        classList={{
          "st-badge--ok": o().state === "done",
          "st-badge--danger": failed(),
          "st-badge--accent": o().state === "queued" || o().state === "taken",
        }}
      >
        {t(`settings:configuration.orders.state.${o().state}`)}
      </span>{" "}
      {what(o())}
      <Show when={o().version}>{(v) => <> · {v()}</>}</Show>
      <span class="table__muted"> · {formatDateTime(o().at)}</span>
      <Show when={o().detail}>
        <p class="st-config__detail">{o().detail}</p>
      </Show>
      <Show when={o().lines.length > 0}>
        <details>
          <summary>{t("settings:configuration.orders.lines", { count: o().lines.length })}</summary>
          <pre class="st-config__pre">{o().lines.join("\n")}</pre>
        </details>
      </Show>
    </li>
  );
};

/** A release's archive and its SHA256SUMS, sent to the agent. */
const UploadForm: Component<{ onSent: () => void }> = (props) => {
  const [archive, setArchive] = createSignal<File>();
  const [sums, setSums] = createSignal<File>();
  const step = useStep(() => props.onSent());
  const send = (a: File, s: File) =>
    step.run(async () => {
      const text = await s.text();
      const named = archiveInSums(text);
      if (named && named !== a.name)
        throw new Error(t("settings:configuration.orders.otherName", { name: named }));
      const bytes = new Uint8Array(await a.arrayBuffer());
      await configurationApi.upload(a.name, toBase64(bytes), text);
      return t("settings:configuration.orders.sent");
    });
  return (
    <form
      class="st-form st-config__upload"
      onSubmit={(e) => {
        e.preventDefault();
        const a = archive();
        const s = sums();
        if (a && s) void send(a, s);
      }}
    >
      <label class="st-field">
        <span class="st-field__label">{t("settings:configuration.orders.archive")}</span>
        <input
          type="file"
          accept=".tar.gz,.tgz,application/gzip"
          data-testid="config-archive"
          onChange={(e) => setArchive(e.currentTarget.files?.[0])}
        />
      </label>
      <label class="st-field">
        <span class="st-field__label">{t("settings:configuration.orders.sums")}</span>
        <input
          type="file"
          data-testid="config-sums"
          onChange={(e) => setSums(e.currentTarget.files?.[0])}
        />
      </label>
      <div class="st-actions st-actions--start">
        <button
          type="submit"
          class="fk-btn fk-btn--primary"
          disabled={step.busy() || !archive() || !sums()}
        >
          {t("settings:configuration.orders.send")}
        </button>
      </div>
      <NoticeBox notice={step.notice()} />
    </form>
  );
};

/** A release brought in the browser and the agent's orders with their outcome. */
export const ConfigurationOrders: Component<{
  orders: ConfigOrder[];
  mayLoad: boolean;
  error?: string;
  onChanged: () => void;
}> = (props) => {
  // While an order waits for the agent or runs, read them again.
  const timer = setInterval(() => {
    if (ordersRunning(props.orders)) props.onChanged();
  }, 5000);
  onCleanup(() => clearInterval(timer));
  return (
    <div class="card">
      <h2 class="st-config__h">{t("settings:configuration.orders.title")}</h2>
      <p class="table__muted">{t("settings:configuration.orders.intro")}</p>
      <Show
        when={props.mayLoad}
        fallback={
          <p class="st-notice st-notice--warn">{t("settings:configuration.orders.needsAction")}</p>
        }
      >
        <UploadForm onSent={props.onChanged} />
      </Show>
      <Show when={props.error}>
        <p class="st-notice st-notice--error">{props.error}</p>
      </Show>
      <Show when={props.orders.length > 0}>
        <ul class="st-config__orders">
          <For each={props.orders}>{(o) => <OrderRow order={o} />}</For>
        </ul>
      </Show>
      <p class="table__muted st-config__note">{t("settings:configuration.orders.memory")}</p>
    </div>
  );
};
