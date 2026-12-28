import { lazy, type Component } from "solid-js";
import { defineFeature } from "@knime-orchestador/feature-kit";
import { guarded } from "./SectionGuard";

const view = <M,>(load: () => Promise<M>, pick: (m: M) => Component) =>
  lazy(() => load().then((m) => ({ default: pick(m) })));

/**
 * The platform: the updates, with the toasts and the maintenance notice every
 * section shows.
 */
export const platformFeature = defineFeature({
  id: "platform",
  title: "Platform",
  // The toasts, in sight from any section.
  overlay: view(
    () => import("./Overlay"),
    (m) => m.PlatformOverlay,
  ),
  // The notifications' bell, in the top bar (decision 0113).
  topbar: view(
    () => import("./notifications/Bell"),
    (m) => m.NotificationsBell,
  ),
  routes: [
    // Until the quality screens exist (ADR 0016), the start is Settings;
    // the landing `/access/me` names, a module's page (quality decision 0112).
    {
      path: "/",
      component: view(
        () => import("./Home"),
        (m) => m.Home,
      ),
    },
    // An application of this installation or an installed module's page,
    // inside Government Data; `rest` is a page of it.
    {
      path: "/apps/:id/*rest",
      component: view(
        () => import("./AppFrame"),
        (m) => m.AppFrame,
      ),
    },
    {
      path: "/settings/updates",
      component: guarded(
        "admin:ManageUpdates",
        view(
          () => import("./Updates"),
          (m) => m.Updates,
        ),
      ),
    },
  ],
});

export default platformFeature;
