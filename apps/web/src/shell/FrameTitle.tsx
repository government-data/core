import { createEffect, createResource, onCleanup, Show } from "solid-js";
import { useLocation } from "@solidjs/router";
import { lang, t } from "@knime-orchestador/i18n";
import { accountApps, appIcon } from "../auth/api";
import { openApp } from "./appLinks";

/**
 * In the top bar, while an application's or a module's frame is open
 * (`/apps/<id>`): its menu entry's icon and label; the page's title is the
 * label. Nothing outside a frame.
 */
export function FrameTitle() {
  const location = useLocation();
  // The labels are in the session's language: asked again when it changes.
  const [apps] = createResource(lang, () => accountApps().catch(() => null));
  const open = () => {
    const id = openApp(location.pathname);
    return id ? apps()?.find((a) => a.id === id) : undefined;
  };

  createEffect(() => {
    document.title = open()?.name ?? t("web:app.name");
  });
  onCleanup(() => {
    document.title = t("web:app.name");
  });

  return (
    <Show when={open()}>
      {(app) => (
        <div class="topbar__app">
          <Show when={appIcon(app())}>
            {(icon) => (
              <span
                class="profile-menu__app-icon topbar__app-icon"
                style={{ "mask-image": `url("${icon()}")` }}
                aria-hidden="true"
              />
            )}
          </Show>
          <span class="topbar__app-name">{app().name}</span>
        </div>
      )}
    </Show>
  );
}
