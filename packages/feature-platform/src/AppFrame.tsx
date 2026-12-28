import { useLocation, useNavigate, useParams } from "@solidjs/router";
import { lang } from "@knime-orchestador/i18n";
import {
  createEffect,
  createResource,
  createRoot,
  on,
  onCleanup,
  Show,
  type Component,
} from "solid-js";
import { sessionExpired, watchSessionIn } from "@knime-orchestador/feature-kit";
import { frameSrc, isSignInPage, shellPath, withoutParams } from "./appFramePath";
import type { FrameBar } from "./frameBar";
import { BarWatch } from "./frameBarWatch";
import { FrameFollower, type MenuFrame, type Settings } from "./frameFollow";
import { FrameLoading } from "./frameLoading";
import { endedOnError, frameLoaded, retryFrame } from "./frameRetry";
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
  /** Its menu entry's icon (https or a path of this site). */
  icon?: string;
  /** How a module's page follows the theme and language, and its own top bar
   * (checked by the core). */
  frame?: MenuFrame & { bar?: FrameBar; transient?: string[] };
}

/** The entries the last time they were asked: the next app opens with them at once. */
let known: FramedApp[] | undefined;

async function framedApps(): Promise<FramedApp[]> {
  const r = await fetch("/api/settings/account/apps", { credentials: "same-origin" });
  if (!r.ok) return [];
  const { apps } = (await r.json()) as { apps: FramedApp[] };
  return (known = apps.filter(
    (a) =>
      (a.kind === "app" && a.url.startsWith("https://")) ||
      (a.kind === "module" && a.url.startsWith("/") && !a.url.startsWith("//")),
  ));
}

/** Government Data's theme now: the one chosen, or the system's. */
function currentTheme(): "light" | "dark" {
  const chosen = document.documentElement.dataset.theme;
  if (chosen === "light" || chosen === "dark") return chosen;
  return matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
}

/** The shell's settings a framed module follows. */
function settings(): Settings {
  return { theme: currentTheme(), lang: lang() };
}

/** Each open frame's follower, by id (decision 0094: as its entry declares). */
const followers = new Map<string, FrameFollower>();

/** Each open frame's own top bar, by id, when its entry declares one. */
const bars = new Map<string, BarWatch>();

/** The frame shown now. */
let shownId: string | undefined;

const BAR_VARS = ["top", "height", "right", "ink"].map((v) => `--app-frame-bar-${v}`);

/**
 * The shown frame's bar found and the page wide enough: no top bar, the
 * frame fills the page and the avatar sits over the bar's right end
 * (`app-frame-merged`). Otherwise the top bar stays. While something of
 * the app covers its bar where the avatar sits (a drawer, a modal), the
 * avatar is hidden and out of reach (`app-frame-bar-covered`).
 */
function showMerged() {
  const bar = shownId ? bars.get(shownId) : undefined;
  // The loading screen first: over the whole page, the top bar is hidden
  // in the same task as the switch, before anything is painted.
  loading.show(shownId, bar && { looking: bar.looking, found: !!bar.geometry });
  const at = bar?.geometry;
  const covered = !!at && !!bar?.covered;
  document.body.classList.toggle("app-frame-merged", !!at);
  document.body.classList.toggle("app-frame-bar-covered", covered);
  const topbar = document.querySelector<HTMLElement>(".topbar");
  if (topbar) {
    topbar.inert = covered;
    if (covered) topbar.setAttribute("aria-hidden", "true");
    else topbar.removeAttribute("aria-hidden");
  }
  const style = document.documentElement.style;
  if (!at) {
    for (const v of BAR_VARS) style.removeProperty(v);
    return;
  }
  const values = [`${at.top}px`, `${at.height}px`, `${at.right}px`, bar?.ink ?? ""];
  BAR_VARS.forEach((v, i) => style.setProperty(v, values[i]));
}

/** Measure every open frame's bar again (the shell's theme or size changed). */
function measureBars() {
  for (const b of bars.values()) b.measure();
  showMerged();
}

/** Every open frame, hidden or not, follows a change of theme or language. */
function changed() {
  const now = settings();
  for (const f of followers.values()) void f.change(now);
  measureBars();
}

let watching = false;

/** Watch the theme (`data-theme`, and the system's while "auto") and the language. */
function watchSettings() {
  if (watching) return;
  watching = true;
  new MutationObserver(changed).observe(document.documentElement, {
    attributes: true,
    attributeFilter: ["data-theme"],
  });
  matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => {
    if (!document.documentElement.dataset.theme) changed();
  });
  createRoot(() => createEffect(on(lang, changed, { defer: true })));
  window.addEventListener("resize", measureBars);
}

function followerFor(app: FramedApp & { id: string }, frame: HTMLIFrameElement): FrameFollower {
  const follower = new FrameFollower(
    app.frame ?? {},
    app.url,
    {
      fetch: (url, init) => fetch(url, init),
      setItem: (k, v) => localStorage.setItem(k, v),
      reload: () => {
        try {
          frame.contentWindow?.location.reload();
        } catch {
          // Another origin (a sign-in that left the domain): its next load.
        }
      },
      // Missing outside a secure context: each tab's own queue only.
      locks: navigator.locks as LockManager | undefined,
    },
    app.id,
  );
  followers.set(app.id, follower);
  frame.addEventListener("load", () => void follower.loaded(settings()));
  return follower;
}

/**
 * The open frames by id, kept out of the app's tree: changing the language
 * builds the app again, and a frame that left the page would load again.
 * They live in a layer of their own under Government Data's top bar, shown while
 * their page is open; leaving and coming back finds the application where it
 * was.
 */
const frames = new Map<string, HTMLIFrameElement>();

/** What the open page does when its frame changes address. */
let onMove: ((frame: HTMLIFrameElement) => void) | undefined;

/** The loading screen of the frame's first load (decision 0094). */
const loading = new FrameLoading(
  () => layer(),
  (app) => tr("platform:apps.opening", { app }),
  () => showMerged(),
);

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
  // Its own route changed: its bar is looked for again.
  const routed = () => {
    moved();
    if (frame.dataset.id) bars.get(frame.dataset.id)?.seek();
  };
  frame.addEventListener("load", () => {
    try {
      const win = frame.contentWindow;
      if (!win) return;
      // The app went to Government Data's sign-in (its session is gone): the
      // whole page goes there, and back to this app's page afterwards,
      // rather than a sign-in inside the frame.
      if (isSignInPage(win.location.pathname)) {
        sessionExpired();
        return;
      }
      // The person coming back inside the app counts for the session guard.
      watchSessionIn(win);
      const h = win.history;
      for (const name of ["pushState", "replaceState"] as const) {
        const original = h[name].bind(h);
        h[name] = (...args: Parameters<History["pushState"]>) => {
          original(...args);
          routed();
        };
      }
      win.addEventListener("popstate", routed);
      win.addEventListener("hashchange", routed);
      frameLoaded(frame);
    } catch {
      // Another origin: for an app of this site, the browser's error page
      // (a load failed on the way), loaded again a few times; else a
      // sign-in that left the domain, nothing to follow.
      if (endedOnError(frame.dataset.entry ?? "/", location.origin)) retryFrame(frame);
    }
    moved();
  });
}

function frameFor(app: FramedApp & { id: string }, src: string): HTMLIFrameElement {
  let frame = frames.get(app.id);
  if (!frame) {
    watchSettings();
    const created = document.createElement("iframe");
    created.className = "app-frame";
    created.title = app.name;
    created.dataset.id = app.id;
    created.dataset.entry = app.url;
    created.dataset.transient = (app.frame?.transient ?? []).join(",");
    watch(created);
    layer().append(created);
    frames.set(app.id, created);
    if (app.frame?.bar) bars.set(app.id, new BarWatch(created, app.frame.bar, showMerged));
    // After the bar watch's: on its load, the bar is already looked for.
    loading.start(app.id, { name: app.name, icon: app.icon, bar: !!app.frame?.bar });
    created.addEventListener("load", () => {
      loading.loaded(app.id);
      showMerged();
    });
    created.addEventListener("error", () => {
      loading.failed(app.id);
      showMerged();
    });
    // Its storage and request before its first load; it opens anyway once
    // they are done or timed out.
    void followerFor(app, created)
      .open(settings())
      .finally(() => {
        if (!created.getAttribute("src")) created.src = src;
      });
    frame = created;
  }
  return frame;
}

/** The frame's page as Government Data's address; `undefined` outside it. */
function frameShellPath(frame: HTMLIFrameElement): string | undefined {
  try {
    const at = frame.contentWindow?.location;
    const entry = frame.dataset.entry ?? "/";
    const origin = entry.startsWith("/") ? location.origin : new URL(entry).origin;
    if (!at || at.origin !== origin || !frame.dataset.id) return undefined;
    const transient = frame.dataset.transient?.split(",").filter(Boolean);
    return shellPath(
      frame.dataset.id,
      entry,
      at.pathname,
      withoutParams(at.search, transient),
      at.hash,
    );
  } catch {
    return undefined;
  }
}

/**
 * An application of this installation or a module's page inside Quality
 * Data, as one of its pages: under Government Data's top bar and avatar menu
 * (the way to every other application and back), filling the rest of the
 * page; or, when its entry declares its own top bar and the page is wide,
 * filling the whole page with the avatar over that bar's right end.
 * `/apps/<id>/<rest>` is a page of it, so a link, a reload, back and
 * forward keep it; its own sign-in with Government Data completes inside.
 */
export const AppFrame: Component = () => {
  const params = useParams<{ id: string; rest?: string }>();
  const here = useLocation();
  const navigate = useNavigate();
  const [apps] = createResource(framedApps);
  const app = () => (apps() ?? known)?.find((a) => a.id === params.id);
  const shownPath = () => `${here.pathname}${here.search}${here.hash}`;

  // The frame moved: Government Data's address follows, replacing it (the
  // frame's own move is already a step of the browser's history).
  const follow = (frame: HTMLIFrameElement) => {
    if (frame.hidden || frame.dataset.id !== params.id) return;
    const next = frameShellPath(frame);
    if (next && next !== shownPath()) navigate(next, { replace: true, scroll: false });
  };

  createEffect(() => {
    const a = app();
    if (!a?.id) return;
    // A parameter the page carries only while open (its `transient`) is not
    // opened from an address (an older link, a bookmark).
    const search = withoutParams(here.search, a.frame?.transient);
    const src = frameSrc(a.url, params.rest ?? "", search, here.hash);
    const known = frames.has(a.id);
    const frame = frameFor({ ...a, id: a.id }, src);
    if (frame.dataset.entry !== a.url) {
      // Another language gives another entry (a guide's /docs/es/): the
      // application opens again there.
      frame.dataset.entry = a.url;
      frame.src = a.url;
    } else if (known && (params.rest || search || here.hash)) {
      // A link to another of its pages than the one it shows: open it.
      const at = frameShellPath(frame);
      if (at && at !== shownPath()) frame.src = src;
    }
    onMove = follow;
    document.body.classList.add("app-frame-open");
    shownId = a.id;
    frame.hidden = false;
    // Shown again: where its bar is now, before it is painted.
    bars.get(a.id)?.measure();
    showMerged();
    follow(frame);
    onCleanup(() => {
      frame.hidden = true;
      if (onMove === follow) onMove = undefined;
      if (shownId === a.id) shownId = undefined;
      showMerged();
      document.body.classList.remove("app-frame-open");
    });
  });

  return (
    <Show when={apps.state === "ready" && !app()}>
      <p class="table__muted">{tr("platform:apps.unknown")}</p>
    </Show>
  );
};
