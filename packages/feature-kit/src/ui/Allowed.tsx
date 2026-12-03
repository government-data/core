import { Show, type JSX } from "solid-js";
import { A } from "@solidjs/router";
import { t } from "./i18n";

/** The refusal a page shows to whoever may not see it (the API refuses them too). */
export function Denied(): JSX.Element {
  return (
    <section class="feature">
      <header class="feature__header">
        <h1 class="feature__title">{t("kit:denied.title")}</h1>
        <p class="feature__subtitle">{t("kit:denied.body")}</p>
      </header>
      <A class="link" href="/">
        {t("kit:denied.back")}
      </A>
    </section>
  );
}

/**
 * A page for whoever `allowed` says (read reactively; `undefined` while
 * what the person may do is not known yet, which shows nothing): the
 * others get {@link Denied}.
 */
export function Allowed(props: {
  allowed: () => boolean | undefined;
  children: JSX.Element;
}): JSX.Element {
  return (
    <Show when={props.allowed() !== undefined}>
      <Show when={props.allowed()} fallback={<Denied />}>
        {props.children}
      </Show>
    </Show>
  );
}
