/* @refresh reload */
import "./i18n";
import { render } from "solid-js/web";
import { followStoredLang } from "@knime-orchestador/i18n";
import { App } from "./App";
import { watchTables } from "./shell/tableLabels";
import { initTheme } from "./shell/theme";
import "./shell/theme.css";
import "./shell/admin.css";

const container = document.getElementById("root");
if (!container) {
  throw new Error("Root element #root not found");
}

// The remembered theme, before the app paints.
initTheme();
// The language chosen in another tab, followed while the page is open (its
// frames follow it with the shell).
followStoredLang();
render(() => <App />, container);
// On a phone tables show as cards: each cell names its column.
watchTables();
