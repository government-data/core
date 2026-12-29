import { createResource, createRoot, Match, Switch, type Component, type Resource } from "solid-js";
import { meApi, type Me } from "./api";
import { SectionHeader } from "./common";
import { t } from "./i18n";
import { sectionAccess } from "./sectionAccess";

// What the person may do, read once and owned by a root of its own (as the
// home page's cards read it); the API checks again on every call.
let actions: Resource<Me> | undefined;
export const whoResource = (): Resource<Me> =>
  (actions ??= createRoot(() => createResource(meApi)[0]));

/** "No access to this section", with the way back to Settings. */
export const NoAccess: Component = () => (
  <section class="feature" role="status">
    <SectionHeader title={t("settings:noAccess.title")} subtitle={t("settings:noAccess.body")} />
  </section>
);

/** `page` for whoever may do `action` (any of a list); {@link NoAccess} for anyone else. */
export function guarded(action: string | readonly string[], page: Component): Component {
  return () => {
    const me = whoResource();
    const access = () => sectionAccess(me.state, me.state === "ready" ? me() : undefined, action);
    const Page = page;
    return (
      <Switch>
        <Match when={access() === "refuse"}>
          <NoAccess />
        </Match>
        <Match when={access() === "show"}>
          <Page />
        </Match>
      </Switch>
    );
  };
}
