/**
 * A framed module's own top bar, watched in its page (same origin only):
 * on each load the CSS of `frameBar.ts` is adopted into the page, the bar
 * is looked for (every 100 ms for 3 s) and measured again whenever it,
 * the page's theme or route, or the shell changes. `geometry` and `ink`
 * say where the shell's avatar sits; `undefined` keeps the shell's top bar.
 */
import {
  BAR_POLL_MS,
  BAR_WAIT_MS,
  backgroundOf,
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
      this.seek();
    } catch {
      // Another origin (a sign-in that left the domain), or no valid bar.
      this.set(undefined, undefined);
    }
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
    return true;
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
    const same = ink === this.ink && JSON.stringify(geometry) === JSON.stringify(this.geometry);
    this.geometry = geometry;
    this.ink = ink;
    if (!same) this.changed();
  }

  private stop() {
    if (this.seeking) clearInterval(this.seeking);
    this.seeking = undefined;
    this.observed = undefined;
    for (const s of this.stops.splice(0)) s();
  }
}
