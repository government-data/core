import { For, Show } from "solid-js";
import { A, useLocation } from "@solidjs/router";
import { t } from "@knime-orchestador/i18n";
import { appIcon, type AccountApp } from "../auth/api";
import { appHref, openApp } from "./appLinks";

/**
 * In the profile menu, where else to go: this installation's applications
 * (the lake console…) and its modules' pages.
 */
export function AppsMenu(props: {
  /** The other applications; `null` when they did not answer. */
  apps: AccountApp[] | null | undefined;
  onClose: () => void;
  onLeave: (e: MouseEvent, message: string) => void;
}) {
  // Every one opens inside (/apps/<id>); the one open now is marked.
  const location = useLocation();
  const isOpen = (app: AccountApp) => app.current || openApp(location.pathname) === app.id;
  // Inside one, Quality Data is one more to go to (the way back).
  const inApp = () => location.pathname.startsWith("/apps/");
  const hasApps = () => inApp() || (props.apps?.length ?? 0) > 0;
  return (
    <Show when={hasApps()}>
      <>
        <div class="profile-menu__divider" />
        <nav class="profile-menu" aria-label={t("web:shell.apps")}>
          <span class="profile-menu__heading">{t("web:shell.apps")}</span>
          <Show when={inApp()}>
            <A
              class="profile-menu__item profile-menu__app"
              role="menuitem"
              href="/"
              onClick={() => props.onClose()}
            >
              {/* The core: its settings (decision 0107), drawn as a module's icon. */}
              <span class="profile-menu__icon">
                <span
                  class="profile-menu__app-icon"
                  style={{ "mask-image": 'url("/settings.svg")' }}
                  aria-hidden="true"
                />
              </span>
              <span class="profile-menu__app-text">
                <span class="profile-menu__app-name">{t("web:shell.settings")}</span>
                <span class="profile-menu__app-detail">{t("web:shell.backToApp")}</span>
              </span>
            </A>
          </Show>
          <Show when={props.apps?.length ? props.apps : undefined}>
            {(list) => (
              <For each={list()}>
                {(app) => (
                  <a
                    class="profile-menu__item profile-menu__app"
                    classList={{ "profile-menu__app--current": isOpen(app) }}
                    role="menuitem"
                    // This installation's applications (the lake console…) and the
                    // modules' pages (the user guide…) open inside, under
                    // this menu.
                    href={appHref(app)}
                    rel={appHref(app).startsWith("/apps/") ? undefined : "external"}
                    aria-current={isOpen(app) ? "page" : undefined}
                    onClick={(e) => {
                      if (appHref(app).startsWith("/apps/")) return props.onClose();
                      if (!app.current) props.onLeave(e, t("web:shell.opening", { app: app.name }));
                    }}
                  >
                    <Show when={appIcon(app)}>
                      {(icon) => (
                        <span class="profile-menu__icon">
                          <span
                            class="profile-menu__app-icon"
                            style={{ "mask-image": `url("${icon()}")` }}
                            aria-hidden="true"
                          />
                        </span>
                      )}
                    </Show>
                    <span class="profile-menu__app-text">
                      <span class="profile-menu__app-name">{app.name}</span>
                      <span class="profile-menu__app-detail">{app.detail}</span>
                    </span>
                  </a>
                )}
              </For>
            )}
          </Show>
        </nav>
      </>
    </Show>
  );
}
