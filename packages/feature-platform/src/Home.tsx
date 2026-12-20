import { Navigate } from "@solidjs/router";
import { createEffect, createResource, Show, type Component } from "solid-js";
import { landingOf } from "@knime-orchestador/feature-kit";
import { platformApi, type Me } from "./api";

/** The page `me` starts on outside Government Data, if any. */
export function startsElsewhere(me: Me | undefined): string | undefined {
  return landingOf(me)?.url;
}

/**
 * Where Government Data starts: Settings (until the quality screens exist,
 * ADR 0016), or, for whoever `/access/me` names a landing (an owner of
 * records: the owners' dashboard, quality decision 0112), that page of a
 * module outside this application.
 */
export const Home: Component = () => {
  const [me] = createResource(() => platformApi.me().catch(() => undefined));
  createEffect(() => {
    const url = startsElsewhere(me());
    if (url) window.location.replace(url);
  });
  return (
    <Show when={!me.loading && !startsElsewhere(me())}>
      <Navigate href="/settings" />
    </Show>
  );
};
