/**
 * A framed module's own top bar, over which the shell puts its avatar, as
 * its menu entry declares it (`frame.bar`, checked by the core): the bar's
 * selector, the module's controls to hide and the room kept free at the
 * bar's right end. The CSS put in the module's page is built from those
 * parts alone. Nothing here names a module.
 */

/** The entry's `frame.bar`. */
export interface FrameBar {
  selector: string;
  hide?: string[];
  room?: number;
}

/** Where the avatar sits over the bar, in the frame's (and so the page's) pixels. */
export interface BarGeometry {
  top: number;
  height: number;
  /** From the bar's right end to the page's right edge. */
  right: number;
}

/** The shell's mobile breakpoint: at this width or narrower the top bar stays. */
export const MOBILE_MAX_PX = 768;
/** How long after a load the bar is looked for, and how often. */
export const BAR_WAIT_MS = 3000;
export const BAR_POLL_MS = 100;
/** The avatar's ink over a dark bar, and over a light one. */
export const LIGHT_INK = "#f5f5f7";
export const DARK_INK = "#1c1c22";

const MAX_SELECTOR = 200;
const MAX_HIDE = 8;
const PSEUDOS = [
  ":not(",
  ":has(",
  ":is(",
  ":where(",
  ":first-child",
  ":last-child",
  ":nth-child(",
  ":nth-of-type(",
  ":first-of-type",
  ":last-of-type",
];

/** `rest` starts with `pseudo`, and a name without `(` ends there. */
function startsPseudo(rest: string, pseudo: string): boolean {
  if (!rest.startsWith(pseudo)) return false;
  return pseudo.endsWith("(") || !/^[A-Za-z0-9_-]/.test(rest.slice(pseudo.length));
}

/** `[]` and `()` nest correctly, `"` is paired and opens only right inside `[...]`. */
function isNested(selector: string): boolean {
  const open: string[] = [];
  let quoted = false;
  for (const c of selector) {
    if (quoted) {
      if (c === '"') quoted = false;
    } else if (c === '"') {
      if (open.at(-1) !== "[") return false;
      quoted = true;
    } else if (c === "[" || c === "(") {
      open.push(c);
    } else if (c === "]" || c === ")") {
      if (open.pop() !== (c === "]" ? "[" : "(")) return false;
    }
  }
  return !quoted && open.length === 0;
}

/**
 * One selector of the subset the core accepts (checked again here, as the
 * core and the agent check it): 1 to 200 characters of
 * `[A-Za-z0-9 _#.>+~*()[]="^$|-]` and `:`, not blank, no `url(` or `::`,
 * every `:` one of the allowed pseudo-classes, brackets nested and quotes
 * only inside `[...]`.
 */
export function isSelector(selector: unknown): selector is string {
  if (typeof selector !== "string") return false;
  if (selector.length < 1 || selector.length > MAX_SELECTOR || !selector.trim()) return false;
  if (!/^[A-Za-z0-9 _#.>+~*()[\]="^$|:-]+$/.test(selector)) return false;
  if (selector.toLowerCase().includes("url(") || selector.includes("::")) return false;
  for (let i = selector.indexOf(":"); i >= 0; i = selector.indexOf(":", i + 1)) {
    const rest = selector.slice(i);
    if (!PSEUDOS.some((p) => startsPseudo(rest, p))) return false;
  }
  return isNested(selector);
}

/**
 * The CSS for `bar`, from its parts alone: the room as the bar's
 * padding-inline-end and each hidden control as `display: none`. A selector
 * that fails the check, or that `parses` (the page's own parser) refuses,
 * is left out; `undefined` when the bar's own selector is.
 */
export function barCss(
  bar: FrameBar,
  parses: (selector: string) => boolean = () => true,
): string | undefined {
  const ok = (s: unknown): s is string => isSelector(s) && parses(s);
  if (!ok(bar.selector)) return undefined;
  const rules: string[] = [];
  const room = bar.room;
  if (typeof room === "number" && Number.isInteger(room) && room >= 1 && room <= 16) {
    rules.push(`${bar.selector} { padding-inline-end: ${room}rem !important; }`);
  }
  for (const hide of (Array.isArray(bar.hide) ? bar.hide : []).slice(0, MAX_HIDE)) {
    if (ok(hide)) rules.push(`${hide} { display: none !important; }`);
  }
  return rules.join("\n");
}

/** A color as red, green, blue (0–255) and alpha (0–1). */
export type Rgba = [number, number, number, number];

/** The avatar's ink over `background`: light below a luminance of 128, dark otherwise. */
export function inkFor(background: Rgba | undefined): string {
  if (!background) return DARK_INK;
  const [r, g, b] = background;
  return 0.2126 * r + 0.7152 * g + 0.0722 * b < 128 ? LIGHT_INK : DARK_INK;
}

/** An element as far as the ink needs it: its parent and its computed background. */
export interface Painted {
  parentElement: Painted | null;
}

/**
 * The first background that is not transparent from `el` up, as `toRgba`
 * reads it (`undefined`: none, the page's default white).
 */
export function backgroundOf<E extends Painted>(
  el: E,
  backgroundColor: (el: E) => string,
  toRgba: (color: string) => Rgba | undefined,
): Rgba | undefined {
  for (let at: E | null = el; at; at = at.parentElement as E | null) {
    const rgba = toRgba(backgroundColor(at));
    if (rgba && rgba[3] > 0) return rgba;
  }
  return undefined;
}

/** A rectangle as `getBoundingClientRect` gives it. */
export interface Box {
  top: number;
  height: number;
  right: number;
}

/**
 * Where the avatar sits: as high as the bar and from its right end to the
 * frame's right edge (the frame fills the page while merged). `undefined`
 * when the bar has no height or the page is a phone's.
 */
export function barGeometry(
  bar: Box,
  frameWidth: number,
  pageWidth: number,
): BarGeometry | undefined {
  if (!(bar.height > 0) || pageWidth <= MOBILE_MAX_PX) return undefined;
  return {
    top: Math.max(0, bar.top),
    height: bar.height,
    right: Math.max(0, frameWidth - bar.right),
  };
}

/**
 * From the bar's right end to the avatar's center: the shell's top bar
 * padding (0.5rem), the avatar button's (0.5rem) and half the avatar (16 px).
 */
export const AVATAR_INSET_PX = 32;

/** The avatar's center in the frame's pixels, for the bar at `at`. */
export function avatarPoint(at: BarGeometry, frameWidth: number): { x: number; y: number } {
  return {
    x: Math.max(0, frameWidth - at.right - AVATAR_INSET_PX),
    y: at.top + at.height / 2,
  };
}

/**
 * Whether the app's bar is what shows at the avatar's spot: `hit` (the
 * page's top element there) is the bar or inside it, the room it keeps
 * included; nothing there covers it either. A drawer, a modal, its mask or
 * any other element of the app over that spot covers it.
 */
export function barShownAt<N>(bar: { contains(other: N): boolean }, hit: N | null): boolean {
  return hit === null || bar.contains(hit);
}

/**
 * The app's bar's stacking order while it stays at the top: above the
 * page's own flow, under anything the app stacks (its drawers, dialogs,
 * masks and other sticky heads, which then cover the avatar's spot).
 */
export const BAR_Z_INDEX = 1;

/**
 * The CSS that keeps the app's bar at the top of its page while merged:
 * `position: sticky; top: 0` and, when the bar sets none, `BAR_Z_INDEX`. Empty when the bar already stays (`fixed` or
 * `sticky`, as its page lays it out without this CSS). `selector` is the
 * bar's, already checked by `barCss`.
 */
export function stuckCss(selector: string, position: string, zIndex: string): string {
  if (position === "fixed" || position === "sticky") return "";
  const z = zIndex === "auto" ? ` z-index: ${BAR_Z_INDEX} !important;` : "";
  return `${selector} { position: sticky !important; top: 0 !important;${z} }`;
}
