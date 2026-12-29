import "./settings.css";
import { createEffect, createResource, createSignal, on, Show, type Component } from "solid-js";
import { configurationApi, refusalText } from "./configurationApi";
import { ConfigurationItems } from "./ConfigurationItems";
import { ConfigurationOrders } from "./ConfigurationOrders";
import { ConfigurationReleases, stageable } from "./ConfigurationReleases";
import { ConfigurationSeed } from "./ConfigurationSeed";
import { ConfigurationStages } from "./ConfigurationStages";
import { SectionHeader } from "./common";
import { t } from "./i18n";

/**
 * Settings → Entity configuration (decision 0114): a release brought in the
 * browser (or already received by the agent), its contents chosen and
 * loaded in stages, its seed sown, each step recorded.
 */
export const ConfigurationPage: Component = () => {
  const [orders, { refetch: refetchOrders }] = createResource(configurationApi.orders);
  const [releases, { refetch: refetchReleases }] = createResource(configurationApi.releases);
  const [version, setVersion] = createSignal<string>();
  const [view, { refetch: refetchView }] = createResource(version, (v) => configurationApi.view(v));

  // The newest stageable release, once the list comes (or a new one lands).
  createEffect(
    on(
      () => (releases.error ? undefined : releases()),
      (list) => {
        const staged = (list?.releases ?? []).filter(stageable);
        if (!staged.some((r) => r.version === version())) setVersion(staged[0]?.version);
      },
    ),
  );

  const changed = () => {
    void refetchView();
    void refetchReleases();
  };

  return (
    <section class="feature st-config">
      <SectionHeader
        title={t("settings:configuration.title")}
        subtitle={t("settings:configuration.intro")}
      />
      <ConfigurationOrders
        orders={orders.error ? [] : (orders()?.orders ?? [])}
        mayLoad={!orders.error && (orders()?.may_load ?? false)}
        error={orders.error ? refusalText(orders.error) : undefined}
        onChanged={() => {
          void refetchOrders();
          void refetchReleases();
        }}
      />
      <ConfigurationReleases
        releases={releases.error ? [] : (releases()?.releases ?? [])}
        error={releases.error}
        open={version()}
        onOpen={setVersion}
      />
      <Show when={view.error}>
        <p class="st-notice st-notice--error">{refusalText(view.error)}</p>
      </Show>
      <Show when={version() && !view.error ? view() : undefined}>
        {(v) => (
          <>
            <ConfigurationStages version={version()!} view={v()} onChanged={changed} />
            <ConfigurationItems version={version()!} view={v()} onChanged={changed} />
            <ConfigurationSeed
              view={v()}
              mayLoad={!orders.error && (orders()?.may_load ?? false)}
              onSent={() => void refetchOrders()}
            />
          </>
        )}
      </Show>
    </section>
  );
};
