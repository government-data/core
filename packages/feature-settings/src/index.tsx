import { Navigate } from "@solidjs/router";
import { lazy, type Component } from "solid-js";
import { defineFeature } from "@knime-orchestador/feature-kit";
import { may } from "./api";
import { CardIcon } from "./CardIcon";
import { t } from "./i18n";
import { SettingsNavIcon } from "./NavIcon";
import { guarded, whoResource } from "./SectionGuard";

export { SettingsNavIcon };

const view = <M,>(load: () => Promise<M>, pick: (m: M) => Component) =>
  lazy(() => load().then((m) => ({ default: pick(m) })));

// What the person may do, read the first time Settings' home asks for the
// cards or a section opens, owned by a root of its own; the API checks again.
const who = () => whoResource()();

// The action each system section needs, as its card and the API ask it.
const CONFIGURE = "admin:Configure";
const MACHINES = "admin:ManageMachines";
const AUDIT = "admin:ViewAudit";
// Loading a release uploaded here and sowing its seed (decision 0114): only
// by its exact name, never by a wildcard or the admin role.
const LOAD = "admin:LoadConfiguration";
const ENTITY_CONFIGURATION = [CONFIGURE, LOAD] as const;

/**
 * Settings, reached from the account's menu at the top right, not the
 * sidebar (decision 0043): the home page, «Mi cuenta» and «Usuarios y acceso» (whose tabs
 * show by action; the service accounts, for anyone), and the system part ({@link settingsAdminFeature}): each page
 * for whoever may do its action (ADR 0016), which the API checks.
 */
export const settingsFeature = defineFeature({
  id: "settings",
  get title() {
    return t("settings:nav");
  },
  routes: [
    {
      path: "/settings",
      component: view(
        () => import("./Settings"),
        (m) => m.Settings,
      ),
    },
    {
      path: "/settings/access",
      component: view(
        () => import("./AccessPage"),
        (m) => m.AccessPage,
      ),
    },
    {
      path: "/settings/account",
      component: view(
        () => import("./AccountPage"),
        (m) => m.AccountPage,
      ),
    },
    {
      path: "/settings/service-accounts",
      component: () => <Navigate href="/settings/access?tab=service-accounts" />,
    },
  ],
});

/** The system part of Settings: its cards show by action, and the API
 * refuses whoever may not. */
export const settingsAdminFeature = defineFeature({
  id: "settings-admin",
  get title() {
    return t("settings:nav");
  },
  routes: [
    { path: "/settings/groups", component: () => <Navigate href="/settings/access?tab=groups" /> },
    {
      path: "/settings/policies",
      component: () => <Navigate href="/settings/access?tab=policies" />,
    },
    { path: "/settings/users", component: () => <Navigate href="/settings/access?tab=users" /> },
    {
      path: "/settings/ldap",
      component: guarded(
        CONFIGURE,
        view(
          () => import("./LdapPage"),
          (m) => m.LdapPage,
        ),
      ),
    },
    {
      path: "/settings/mail",
      component: guarded(
        CONFIGURE,
        view(
          () => import("./MailPage"),
          (m) => m.MailPage,
        ),
      ),
    },
    {
      path: "/settings/oauth",
      component: guarded(
        CONFIGURE,
        view(
          () => import("./OAuthPage"),
          (m) => m.OAuthPage,
        ),
      ),
    },
    {
      path: "/settings/platform",
      component: guarded(
        CONFIGURE,
        view(
          () => import("./PlatformPage"),
          (m) => m.PlatformPage,
        ),
      ),
    },
    {
      path: "/settings/machines",
      component: guarded(
        MACHINES,
        view(
          () => import("./MachinesPage"),
          (m) => m.MachinesPage,
        ),
      ),
    },
    {
      path: "/settings/execution",
      component: () => <Navigate href="/settings/machines" />,
    },
    {
      path: "/settings/lake",
      component: guarded(
        MACHINES,
        view(
          () => import("./LakePage"),
          (m) => m.LakePage,
        ),
      ),
    },
    {
      path: "/settings/configuration",
      component: guarded(
        ENTITY_CONFIGURATION,
        view(
          () => import("./ConfigurationPage"),
          (m) => m.ConfigurationPage,
        ),
      ),
    },
    {
      path: "/settings/audit",
      component: guarded(
        AUDIT,
        view(
          () => import("./AuditPage"),
          (m) => m.AuditPage,
        ),
      ),
    },
  ],
  settingsCards: [
    {
      path: "/settings/configuration",
      get label() {
        return t("settings:configuration.card");
      },
      get description() {
        return t("settings:configuration.cardDesc");
      },
      icon: (p) => <CardIcon name="policy" size={p.size} />,
      visible: () => ENTITY_CONFIGURATION.some((a) => may(who(), a)),
    },
    {
      path: "/settings/machines",
      get label() {
        return t("settings:machines.card");
      },
      get description() {
        return t("settings:machines.cardDesc");
      },
      icon: (p) => <CardIcon name="server" size={p.size} />,
      visible: () => may(who(), MACHINES),
    },
    {
      path: "/settings/lake",
      get label() {
        return t("settings:lake.card");
      },
      get description() {
        return t("settings:lake.cardDesc");
      },
      icon: (p) => <CardIcon name="key" size={p.size} />,
      visible: () => may(who(), MACHINES),
    },
    {
      path: "/settings/audit",
      get label() {
        return t("settings:audit.card");
      },
      get description() {
        return t("settings:audit.cardDesc");
      },
      icon: (p) => <CardIcon name="shield" size={p.size} />,
      visible: () => may(who(), AUDIT),
    },
  ],
});

export default settingsFeature;
