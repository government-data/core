/**
 * The loading screen between apps (decision 0094): while a framed app's
 * first load runs, its menu entry's icon and name over a spinner, in the
 * shell's theme. An app that declares its own top bar, on a page wider
 * than a phone's, gets it over the whole page (the shell's top bar
 * included, `body.app-frame-loading`) until its bar is found or the wait
 * for it ends; any other gets it over the frame's area until its load.
 * Only a load the shell starts shows it: never the app's own route
 * changes. Plain DOM, so the browser check runs it as the shell does.
 */
import { MOBILE_MAX_PX } from "./frameBar";

/** Which loading screen shows: over the whole page, over the frame's area, or none. */
export type LoaderMode = "page" | "frame" | undefined;

/** Where a frame's first load is: its page not loaded yet, or its bar looked for. */
export type LoadPhase = "load" | "bar";

/** The longest the whole page is covered: then the shell's top bar comes back. */
export const LOADER_PAGE_MAX_MS = 10_000;
/** How long the screen fades out once done (matches platform.css). */
export const LOADER_FADE_MS = 180;

/** What the loading screen of the shown frame depends on. */
export interface LoaderState {
  phase?: LoadPhase;
  /** Its entry declares a top bar. */
  bar: boolean;
  /** The page is wider than a phone's. */
  wide: boolean;
  /** Its bar watch still looks for the bar after the load. */
  looking: boolean;
  /** Its bar was found (the merged layout). */
  found: boolean;
  /** The whole page has been covered for `LOADER_PAGE_MAX_MS`. */
  overdue: boolean;
}

/** The loading screen for `s`; `undefined` once the first load is done. */
export function loaderMode(s: LoaderState): LoaderMode {
  if (!s.phase || isDone(s)) return undefined;
  if (s.bar && s.wide && !s.overdue) return "page";
  return s.phase === "load" ? "frame" : undefined;
}

/** The first load is over: loaded, and the bar found or no longer looked for. */
export function isDone(s: LoaderState): boolean {
  return s.phase === "bar" && (s.found || !s.looking || !s.bar);
}

/** An entry's icon if it is https or a path of this site (as the shell's menu takes it). */
export function loaderIcon(icon: string | undefined): string | undefined {
  if (!icon) return undefined;
  if (/^https:\/\/[^\s"'()\\]+$/.test(icon)) return icon;
  if (/^\/[A-Za-z0-9_.-][A-Za-z0-9/_.-]*$/.test(icon) && !icon.includes("//")) return icon;
  return undefined;
}

/** The app whose frame loads, as its menu entry names it. */
export interface LoadingApp {
  name: string;
  icon?: string;
  bar: boolean;
}

/** The bar watch of the shown frame, as far as the loading screen needs it. */
export interface BarState {
  looking: boolean;
  found: boolean;
}

const SVG = "http://www.w3.org/2000/svg";

/** The spinner: a faint ring and an arc of it turning (the arc of `kn-spin`'s icon). */
function spinner(doc: Document): SVGSVGElement {
  const svg = doc.createElementNS(SVG, "svg");
  svg.setAttribute("class", "app-frame-loader__ring");
  svg.setAttribute("viewBox", "0 0 48 48");
  svg.setAttribute("aria-hidden", "true");
  const track = doc.createElementNS(SVG, "circle");
  track.setAttribute("class", "app-frame-loader__track");
  for (const [k, v] of [
    ["cx", "24"],
    ["cy", "24"],
    ["r", "21"],
  ])
    track.setAttribute(k, v);
  const arc = doc.createElementNS(SVG, "path");
  arc.setAttribute("class", "app-frame-loader__arc");
  arc.setAttribute("d", "M24 3a21 21 0 0 1 21 21");
  svg.append(track, arc);
  return svg;
}

/**
 * The loading screen of the frames in `host`: one element at a time,
 * for the shown frame, from each frame's phase (`start`, `loaded`,
 * `failed`) and its bar watch (`show`).
 */
export class FrameLoading {
  private readonly phases = new Map<string, { phase: LoadPhase; since: number }>();
  private readonly apps = new Map<string, LoadingApp>();
  private screen: { id: string; mode: Exclude<LoaderMode, undefined>; el: HTMLElement } | undefined;
  private timer: ReturnType<typeof setTimeout> | undefined;

  constructor(
    private readonly host: () => HTMLElement,
    /** «Opening <app>…» in the shell's language. */
    private readonly text: (name: string) => string,
    /** Show the shown frame again (its loading screen and layout). */
    private readonly again: () => void,
  ) {}

  /** The shell starts the first load of frame `id`. */
  start(id: string, app: LoadingApp) {
    this.apps.set(id, app);
    this.phases.set(id, { phase: "load", since: Date.now() });
    clearTimeout(this.timer);
    this.timer = setTimeout(() => this.again(), LOADER_PAGE_MAX_MS + 10);
  }

  /** Frame `id` loaded a page: its bar is looked for next, if it has one. */
  loaded(id: string) {
    const at = this.phases.get(id);
    if (at) at.phase = "bar";
  }

  /** Frame `id` failed to load: no loading screen for it. */
  failed(id: string) {
    this.phases.delete(id);
  }

  /** Whether frame `id` covers the whole page now (decided before the shell paints). */
  show(id: string | undefined, bar: BarState | undefined): LoaderMode {
    const at = id ? this.phases.get(id) : undefined;
    const app = id ? this.apps.get(id) : undefined;
    const state: LoaderState = {
      phase: at?.phase,
      bar: !!app?.bar && !!bar,
      wide: window.innerWidth > MOBILE_MAX_PX,
      looking: !!bar?.looking,
      found: !!bar?.found,
      overdue: !!at && Date.now() - at.since >= LOADER_PAGE_MAX_MS,
    };
    if (id && isDone(state)) this.phases.delete(id);
    const mode = loaderMode(state);
    document.body.classList.toggle("app-frame-loading", mode === "page");
    if (!mode || !id || !app) this.leave();
    else if (this.screen?.id !== id || this.screen.mode !== mode) this.enter(id, mode, app);
    return mode;
  }

  private enter(id: string, mode: Exclude<LoaderMode, undefined>, app: LoadingApp) {
    // The same app's screen only changes where it sits (no fade again).
    if (this.screen?.id === id) {
      this.screen.el.className = `app-frame-loader app-frame-loader--${mode}`;
      this.screen.mode = mode;
      return;
    }
    this.screen?.el.remove();
    const doc = document;
    const el = doc.createElement("div");
    el.className = `app-frame-loader app-frame-loader--${mode}`;
    el.setAttribute("role", "status");
    el.setAttribute("aria-busy", "true");
    el.setAttribute("aria-live", "polite");
    const body = doc.createElement("div");
    body.className = "app-frame-loader__body";
    const mark = doc.createElement("span");
    mark.className = "app-frame-loader__mark";
    mark.append(spinner(doc));
    const icon = loaderIcon(app.icon);
    if (icon) {
      const img = doc.createElement("span");
      img.className = "app-frame-loader__icon";
      img.style.setProperty("mask-image", `url("${icon}")`);
      img.style.setProperty("-webkit-mask-image", `url("${icon}")`);
      mark.append(img);
    }
    const name = doc.createElement("span");
    name.className = "app-frame-loader__name";
    name.setAttribute("aria-hidden", "true");
    name.textContent = app.name;
    const said = doc.createElement("span");
    said.className = "sr-only";
    said.textContent = this.text(app.name);
    body.append(mark, name, said);
    el.append(body);
    this.host().append(el);
    this.screen = { id, mode, el };
  }

  /** Fade the screen out, then take it away. */
  private leave() {
    const shown = this.screen;
    if (!shown) return;
    this.screen = undefined;
    shown.el.setAttribute("aria-busy", "false");
    shown.el.classList.add("app-frame-loader--leaving");
    setTimeout(() => shown.el.remove(), LOADER_FADE_MS);
  }
}
