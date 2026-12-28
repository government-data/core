import { createResource, Match, Switch, type Component } from "solid-js";
import { may, platformApi } from "./api";
import { Page } from "./common";
import { tr } from "./i18n";

/**
 * `page` for whoever may do `action` (as the Settings card that leads to it
 * shows by it); "no access to this section" for anyone else, instead of a
 * page whose calls the API refuses. An unreadable `/access/me` shows the
 * page: the API still decides.
 */
export function guarded(action: string, page: Component): Component {
  return () => {
    const [me] = createResource(platformApi.me);
    const Shown = page;
    return (
      <Switch>
        <Match when={me.state === "ready" && !may(me(), action)}>
          <Page
            title={tr("platform:common.noAccess")}
            subtitle={tr("platform:common.noAccessBody")}
            back={{ href: "/settings", label: tr("platform:common.backToSettings") }}
          >
            {null}
          </Page>
        </Match>
        <Match when={me.state === "errored" || (me.state === "ready" && may(me(), action))}>
          <Shown />
        </Match>
      </Switch>
    );
  };
}
