import { Navigate } from "@solidjs/router";
import { createEffect, createResource, Show, type Component } from "solid-js";
import { ADVISOR_DASHBOARD, onlyAdvisor } from "@knime-orchestador/feature-kit";
import { platformApi, type Me } from "./api";

/** Whether `me` may only read the advisors' dashboard. */
export function startsOnDashboard(me: Me | undefined): boolean {
  return onlyAdvisor(me && { is_admin: me.is_admin, actions: me.actions ?? [] });
}

/**
 * Where Government Data starts: Settings (until the quality screens exist,
 * ADR 0016), or, for whoever may only read the advisors' dashboard, that
 * dashboard (decision 0098, ruling 7), a page of the BI module outside
 * this application.
 */
export const Home: Component = () => {
  const [me] = createResource(() => platformApi.me().catch(() => undefined));
  createEffect(() => {
    if (startsOnDashboard(me())) window.location.replace(ADVISOR_DASHBOARD);
  });
  return (
    <Show when={!me.loading && !startsOnDashboard(me())}>
      <Navigate href="/settings" />
    </Show>
  );
};
