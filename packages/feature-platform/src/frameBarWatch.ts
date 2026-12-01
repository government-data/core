/**
 * A framed module's own top bar, watched in its page (same origin only):
 * on each load the CSS of `frameBar.ts` is adopted into the page, the bar
 * is looked for (every 100 ms for 3 s) and measured again whenever it,
 * the page's theme or route, or the shell changes. `geometry` and `ink`
 * say where the shell's avatar sits; `undefined` keeps the shell's top bar.
 * `covered` says that something of the app (a drawer, a modal, a mask) is
 * over the bar where the avatar sits: the avatar is hidden meanwhile.
 */
import {
  BAR_POLL_MS,
  BAR_WAIT_MS,
  avatarPoint,
  backgroundOf,
  barShownAt,
  barCss,
  barGeometry,
  inkFor,
  type BarGeometry,
  type FrameBar,
  type Rgba,
} from "./frameBar";

/** Any color the browser knows (oklch, color-mix…) as RGBA, through a 1×1 canvas. */
function toRgba(color: string): Rgba | undefined {
  if (!color || color === "transparent") return undefined;
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = 1;
  const ctx = canvas.getContext("2d", { willReadFrequently: true });
  if (!ctx) return undefined;
  ctx.clearRect(0, 0, 1, 1);
  ctx.fillStyle = "rgba(0, 0, 0, 0)";
  ctx.fillStyle = color;
  ctx.fillRect(0, 0, 1, 1);
  const [r, g, b, a] = ctx.getImageData(0, 0, 1, 1).data;
  return [r, g, b, a / 255];
}

export class BarWatch {
  /** Where the avatar sits over the bar; `undefined`: the shell's top bar. */
  geometry: BarGeometry | undefined;
  ink: string | undefined;
  /** Something of the app is over its bar at the avatar's spot. */
  covered = false;
  private checking = 0;
  private stops: (() => void)[] = [];
  private seeking: ReturnType<typeof setInterval> | undefined;

  constructor(
    private readonly frame: HTMLIFrameElement,
    private readonly bar: FrameBar,
    private readonly changed: () => void,
  ) {
    frame.addEventListener("load", () => this.loaded());
  }

  /** A new page in the frame: its CSS, then look for the bar. */
  private loaded() {
    this.stop();
    try {
      const win = this.frame.contentWindow;
      const doc = win?.document;
      if (!win || !doc) throw new Error("no page");
      const css = barCss(this.bar, (s) => {
        try {
          doc.querySelector(s);
          return true;
        } catch {
          return false;
        }
      });
      if (css === undefined) throw new Error("no bar");
      const sheet = new (win as unknown as typeof globalThis).CSSStyleSheet();
      sheet.replaceSync(css);
      doc.adoptedStyleSheets = [...doc.adoptedStyleSheets, sheet];
      const again = () => this.measure();
      const html = new (win as unknown as typeof globalThis).MutationObserver(again);
      html.observe(doc.documentElement, {
        attributes: true,
        attributeFilter: ["class", "style", "data-theme"],
      });
      this.stops.push(() => html.disconnect());
      this.watchCovers(win, doc);
      this.seek();
    } catch {
      // Another origin (a sign-in that left the domain), or no valid bar.
      this.set(undefined, undefined);
      // Nothing is looked for: the shell's loading screen ends.
      this.changed();
    }
  }

  /** The bar is still looked for (after a load or a route change). */
  get looking(): boolean {
    return this.seeking !== undefined;
  }

  /** Look for the bar for up to 3 s (after a load or a route change). */
  seek() {
    if (this.seeking) clearInterval(this.seeking);
    const until = Date.now() + BAR_WAIT_MS;
    const tick = () => {
      const found = this.measure();
      if (found || Date.now() >= until) {
        clearInterval(this.seeking);
        this.seeking = undefined;
        // Not found in time: the shell's top bar.
        if (!found) this.set(undefined, undefined);
        // The look ended (found or not): the shell's loading screen ends.
        this.changed();
      }
    };
    this.seeking = setInterval(tick, BAR_POLL_MS);
    tick();
  }

  /** Measure the bar again; whether it was found and the avatar sits over it. */
  measure(): boolean {
    let el: HTMLElement | null = null;
    try {
      el = this.frame.contentDocument?.querySelector<HTMLElement>(this.bar.selector) ?? null;
    } catch {
      el = null;
    }
    const geometry = el
      ? barGeometry(el.getBoundingClientRect(), this.frame.clientWidth, window.innerWidth)
      : undefined;
    if (!el || !geometry) {
      // Still looking after a load: keep what is shown until the wait ends.
      if (!this.seeking) this.set(undefined, undefined);
      return false;
    }
    this.observe(el);
    const view = el.ownerDocument.defaultView;
    const background = view
      ? backgroundOf(el, (e) => view.getComputedStyle(e).backgroundColor, toRgba)
      : undefined;
    this.set(geometry, inkFor(background));
    this.checkCover();
    return true;
  }

  /**
   * What may open or close an overlay over the bar (its page's elements
   * added, removed or restyled, a click, a key, the end of a transition or
   * an animation) checks again whether the bar is covered.
   */
  private watchCovers(win: Window, doc: Document) {
    const check = () => this.checkCover();
    const nodes = new (win as unknown as typeof globalThis).MutationObserver(check);
    nodes.observe(doc, {
      childList: true,
      subtree: true,
      attributes: true,
      attributeFilter: ["class", "style", "hidden", "open"],
    });
    this.stops.push(() => nodes.disconnect());
    for (const event of ["click", "keyup", "transitionend", "animationend"]) {
      win.addEventListener(event, check, true);
      this.stops.push(() => win.removeEventListener(event, check, true));
    }
  }

  /** Check whether the bar is covered on the next frame, at most once a frame. */
  checkCover() {
    if (this.checking) return;
    this.checking = requestAnimationFrame(() => {
      this.checking = 0;
      this.setCovered(this.isCovered());
    });
  }

  /** One hit test at the avatar's center, in the frame's pixels. */
  private isCovered(): boolean {
    const bar = this.observed;
    if (!bar || !this.geometry) return false;
    try {
      const at = avatarPoint(this.geometry, this.frame.clientWidth);
      return !barShownAt(bar, bar.ownerDocument.elementFromPoint(at.x, at.y));
    } catch {
      return false;
    }
  }

  private setCovered(covered: boolean) {
    if (covered === this.covered) return;
    this.covered = covered;
    this.changed();
  }

  private observed: Element | undefined;

  /** The bar's own size changes measure again. */
  private observe(el: HTMLElement) {
    if (this.observed === el) return;
    this.observed = el;
    const sizes = new ResizeObserver(() => this.measure());
    sizes.observe(el);
    this.stops.push(() => sizes.disconnect());
  }

  private set(geometry: BarGeometry | undefined, ink: string | undefined) {
    if (!geometry) this.covered = false;
    const same = ink === this.ink && JSON.stringify(geometry) === JSON.stringify(this.geometry);
    this.geometry = geometry;
    this.ink = ink;
    if (!same) this.changed();
  }

  private stop() {
    if (this.seeking) clearInterval(this.seeking);
    this.seeking = undefined;
    if (this.checking) cancelAnimationFrame(this.checking);
    this.checking = 0;
    this.observed = undefined;
    for (const s of this.stops.splice(0)) s();
  }
}
