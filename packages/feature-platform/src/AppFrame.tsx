import { useLocation, useNavigate, useParams } from "@solidjs/router";
import { lang } from "@knime-orchestador/i18n";
import { createEffect, createResource, onCleanup, Show, type Component } from "solid-js";
import { frameSrc, shellPath } from "./appFramePath";
import { tr } from "./i18n";
import "./platform.css";

/**
 * Where the person can go from the avatar's menu: an application that signs
 * in with this installation (`kind: app`, an https address) or an installed
 * module's page on this site (`kind: module`, a path). Both open here.
 */
interface FramedApp {
  kind?: string;
  id?: string;
  name: string;
  url: string;
}

async function framedApps(): Promise<FramedApp[]> {
  const r = await fetch("/api/settings/account/apps", { credentials: "same-origin" });
  if (!r.ok) return [];
  const { apps } = (await r.json()) as { apps: FramedApp[] };
  return apps.filter(
    (a) =>
      (a.kind === "app" && a.url.startsWith("https://")) ||
      (a.kind === "module" && a.url.startsWith("/") && !a.url.startsWith("//")),
  );
}

/** Quality Data's theme now: the one chosen, or the system's. */
function currentTheme(): "light" | "dark" {
  const chosen = document.documentElement.dataset.theme;
  if (chosen === "light" || chosen === "dark") return chosen;
  return matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
}

/**
 * Quality Data's language and theme in this domain's storage, which every
 * framed page shares, for one that reads them on start. No framed page is
 * changed from here: each follows them as it can (and its menu's path, per
 * language).
 */
function shareSettings() {
  try {
    localStorage.setItem("lang", lang());
    localStorage.setItem("i18n_redirected", lang());
    localStorage.setItem("active_theme", currentTheme());
  } catch {
    // Without storage the application keeps its own.
  }
}

/**
 * The open frames by id, kept out of the app's tree: changing the language
 * builds the app again, and a frame that left the page would load again.
 * They live in a layer of their own under Quality Data's top bar, shown while
 * their page is open; leaving and coming back finds the application where it
 * was.
 */
const frames = new Map<string, HTMLIFrameElement>();

/** What the open page does when its frame changes address. */
let onMove: ((frame: HTMLIFrameElement) => void) | undefined;

function layer(): HTMLElement {
  let host = document.getElementById("app-frames");
  if (!host) {
    host = document.createElement("div");
    host.id = "app-frames";
    document.body.append(host);
  }
  return host;
}

/**
 * Tell `onMove` each time the frame's page changes address: a load, or a
 * single page application's own `history` calls, back and forward. Its page
 * is on this same domain, so its window can be reached from here.
 */
function watch(frame: HTMLIFrameElement) {
  const moved = () => onMove?.(frame);
  frame.addEventListener("load", () => {
    try {
      const win = frame.contentWindow;
      if (!win) return;
      const h = win.history;
      for (const name of ["pushState", "replaceState"] as const) {
        const original = h[name].bind(h);
        h[name] = (...args: Parameters<History["pushState"]>) => {
          original(...args);
          moved();
        };
      }
      win.addEventListener("popstate", moved);
      win.addEventListener("hashchange", moved);
    } catch {
      // Another origin (a sign-in that left the domain): nothing to follow.
    }
    moved();
  });
}

function frameFor(app: FramedApp & { id: string }, src: string): HTMLIFrameElement {
  let frame = frames.get(app.id);
  if (!frame) {
    shareSettings();
    frame = document.createElement("iframe");
    frame.className = "app-frame";
    frame.title = app.name;
    frame.dataset.id = app.id;
    frame.dataset.entry = app.url;
    frame.src = src;
    watch(frame);
    layer().append(frame);
    frames.set(app.id, frame);
  }
  return frame;
}

/** The frame's page as Quality Data's address; `undefined` outside it. */
function frameShellPath(frame: HTMLIFrameElement): string | undefined {
  try {
    const at = frame.contentWindow?.location;
    const entry = frame.dataset.entry ?? "/";
    const origin = entry.startsWith("/") ? location.origin : new URL(entry).origin;
    if (!at || at.origin !== origin || !frame.dataset.id) return undefined;
    return shellPath(frame.dataset.id, entry, at.pathname, at.search, at.hash);
  } catch {
    return undefined;
  }
}

/**
 * An application of this installation or a module's page inside Quality
 * Data, as one of its pages: under Quality Data's top bar and avatar menu
 * (the way to every other application and back), filling the rest of the
 * page. `/apps/<id>/<rest>` is a page of it, so a link, a reload, back and
 * forward keep it; its own sign-in with Quality Data completes inside.
 */
export const AppFrame: Component = () => {
  const params = useParams<{ id: string; rest?: string }>();
  const here = useLocation();
  const navigate = useNavigate();
  const [apps] = createResource(framedApps);
  const app = () => apps()?.find((a) => a.id === params.id);
  const shownPath = () => `${here.pathname}${here.search}${here.hash}`;

  // The frame moved: Quality Data's address follows, replacing it (the
  // frame's own move is already a step of the browser's history).
  const follow = (frame: HTMLIFrameElement) => {
    if (frame.hidden || frame.dataset.id !== params.id) return;
    const next = frameShellPath(frame);
    if (next && next !== shownPath()) navigate(next, { replace: true, scroll: false });
  };

  createEffect(() => {
    const a = app();
    if (!a?.id) return;
    const src = frameSrc(a.url, params.rest ?? "", here.search, here.hash);
    const known = frames.has(a.id);
    const frame = frameFor({ ...a, id: a.id }, src);
    if (frame.dataset.entry !== a.url) {
      // Another language gives another entry (a guide's /docs/es/): the
      // application opens again there.
      frame.dataset.entry = a.url;
      frame.src = a.url;
    } else if (known && (params.rest || here.search || here.hash)) {
      // A link to another of its pages than the one it shows: open it.
      const at = frameShellPath(frame);
      if (at && at !== shownPath()) frame.src = src;
    }
    onMove = follow;
    document.body.classList.add("app-frame-open");
    frame.hidden = false;
    follow(frame);
    onCleanup(() => {
      frame.hidden = true;
      if (onMove === follow) onMove = undefined;
      document.body.classList.remove("app-frame-open");
    });
  });

  return (
    <Show when={apps.state === "ready" && !app()}>
      <p class="table__muted">{tr("platform:apps.unknown")}</p>
    </Show>
  );
};
